// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Combine

@MainActor
public final class ServiceContainer: ObservableObject {
    private static var isRunningUnitTests: Bool { ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil }
    private static var isSimulator: Bool { ProcessInfo.processInfo.environment["SIMULATOR_DEVICE_NAME"] != nil }

    private static func resolveApplicationRuntime(_ suppliedRuntime: IOSApplicationRuntime?) -> IOSApplicationRuntime {
        if let suppliedRuntime { return suppliedRuntime }
        if isRunningUnitTests {
            let databaseURL = FileManager.default.temporaryDirectory
                .appendingPathComponent("nola-ios-xctest-container-\(UUID().uuidString)", isDirectory: true)
                .appendingPathComponent("nola-product.db", isDirectory: false)
            do { return try IOSApplicationRuntime(databaseURL: databaseURL) }
            catch { fatalError("Unable to create an isolated iOS XCTest application runtime: \(error)") }
        }
        do { return try IOSApplicationRuntime.requireShared() }
        catch { fatalError("Unable to open the canonical iOS application runtime: \(error.localizedDescription)") }
    }

    /// The paired computer that answers while it is chosen. Core itself reaches every other model.
    @Published var host: WebAgentProvider?
    @Published var logger = Logger()
    @Published var medicationService: MedicationService?
    @Published var healthDataSourceEnabled = false
    @Published var chatManager: ChatManager!
    @Published var urlFetcher: URLFetcherService?

    private let mainActorWatchdog = MainActorWatchdog(thresholdSeconds: 8)
    private var cancellables = Set<AnyCancellable>()
    var configurationModel: ModelInfo?

    let modelDownloader: ModelDownloader
    let applicationRuntime: IOSApplicationRuntime
    let activeHandoff = IOSActiveHandoffManager()
    let archiveDaysControl = ApplePreferenceControl(
        AppleDirectoryPreferences.days,
        initial: UserDefaults.standard.object(forKey: IOSConversationOrganizationStore.autoArchiveDaysKey) as? Int,
        normalize: { CorePresentationPolicy.archiveDays($0) }
    )
    let compactionControl = ApplePreferenceControl(
        AppleDirectoryPreferences.compaction, normalize: { CorePresentationPolicy.effectiveCompactionPercent($0) }
    )
    let dataManager: DataManager
    let localJSONStorage: LocalJSONStorage?
    let chatMemoryProfileStore: ChatMemoryProfileStore
    public internal(set) var healthDataSource: HealthDataSource? = nil
    public var conversationStore: ConversationStore?
    lazy var scheduler: Scheduler = Scheduler(container: self)

    init(applicationRuntime suppliedApplicationRuntime: IOSApplicationRuntime? = nil, chatMemoryProfileStore: ChatMemoryProfileStore? = nil) {
        let isRunningUnitTests = Self.isRunningUnitTests
        let applicationRuntime = Self.resolveApplicationRuntime(suppliedApplicationRuntime)
        self.applicationRuntime = applicationRuntime
        if !isRunningUnitTests { mainActorWatchdog.setStage("init:start"); mainActorWatchdog.start(logger: Logger.shared) }

        let logger = Logger()
        self.modelDownloader = ModelDownloader(logger: logger)

        // Earlier versions kept a daily summary of the calendar here. Nothing reads it any more.
        for key in ["cached_daily_summaries", "last_summary_date"] { UserDefaults.standard.removeObject(forKey: key) }

        let localStorage: LocalJSONStorage?
        do { localStorage = try LocalJSONStorage() }
        catch { localStorage = nil; logger.log(.error, "ServiceContainer", "Failed to initialize LocalJSONStorage", metadata: ["error": error.localizedDescription]) }
        self.localJSONStorage = localStorage
        self.dataManager = DataManager(logger: logger, localJSONStorage: localStorage)

        self.chatMemoryProfileStore = chatMemoryProfileStore ?? CanonicalChatMemoryProfileStore(applicationRuntime: applicationRuntime)

        do {
            self.conversationStore = try LocalConversationStore(applicationRuntime: applicationRuntime)
        } catch {
            logger.log(.error, "ServiceContainer", "Failed to initialize ConversationStore", metadata: ["error": error.localizedDescription])
        }

        if !isRunningUnitTests {
            self.urlFetcher = URLFetcherService(logger: logger, maxURLs: ClientConfig.shared.effectiveURLLimit(), maxHistoryEntries: 90, userDefaults: UserDefaults.standard, applicationRuntime: applicationRuntime)
            self.medicationService = MedicationService(logger: logger)
        }
        self.dataManager.attachCanonicalServices(applicationRuntime: applicationRuntime)

        if !isRunningUnitTests {
            _ = self.scheduler
        }

        let resetsRealChatFixture = ProcessInfo.processInfo.arguments.contains("-ui-testing-real-chat-host")
            && ProcessInfo.processInfo.environment["NOLA_REAL_IOS_UI_RESET"] == "1"
        self.chatManager = ChatManager(container: self, restorePersistedState: !isRunningUnitTests && !resetsRealChatFixture)
        if isRunningUnitTests { mainActorWatchdog.setStage("init:done:unit-tests"); return }

        if !resetsRealChatFixture { Task { [weak self] in await self?.scheduler.recoverBoundAutomationExecutions() } }
        AppleNotices.shared.start()
        observeHealthDataSourceToggle()

        Task { @MainActor in
            if Self.isSimulator {
                self.mainActorWatchdog.setStage("startup:checkAndEnableHealthKit:skipped-simulator")
            } else {
                self.mainActorWatchdog.setStage("startup:checkAndEnableHealthKit")
                await checkAndEnableHealthKitIfAuthorized()
                self.mainActorWatchdog.setStage("startup:checkAndEnableHealthKit:done")
            }
        }

        mainActorWatchdog.setStage("init:done")
    }

    private func observeHealthDataSourceToggle() {
        $healthDataSourceEnabled.dropFirst().sink { [weak self] enabled in
            guard let self else { return }
            Task { @MainActor in
                guard self.healthDataSourceEnabled == enabled else { return }
                self.setHealthDataSourceEnabled(enabled)
            }
        }.store(in: &cancellables)
    }

    /// Follows the chosen model. Returns why it cannot answer, so that the chat can say it before anything is sent.
    @discardableResult
    func reconfigureIfPossible(selectedModel: ModelInfo? = nil) -> String? {
        if let selectedModel { configurationModel = selectedModel.redactedForPersistence }
        let selected = configurationModel ?? (try? ModelSelectionManager.lastSelectedModel(using: applicationRuntime))
        let next = selected?.pairedHost
        if next?.config != host?.config { host = next }
        guard let selected else { return nil }
        if selected.isWebBackend {
            return next == nil ? NSLocalizedString("chat.web_host.missing_config_notice", comment: "Incomplete host configuration notice") : nil
        }
        do {
            if selected.isLocal { _ = try IOSPreparedRunModel.localModel(named: selected.id) }
            else { _ = try ModelSelectionManager.cloudRoute(for: selected, using: applicationRuntime) }
            return nil
        } catch {
            logger.log(.warn, "config", "The chosen model cannot answer", metadata: ["modelId": selected.id])
            return error.localizedDescription
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Combine
@preconcurrency import UserNotifications

public struct DataSourceFetchSummary {
    public let events: [RawEvent]
    public let perSourceCounts: [String: Int]
    public let failedSources: [String: String]

    public var metadata: [String: String] {
        var meta = perSourceCounts.mapValues(String.init)
        if !failedSources.isEmpty { meta["errors"] = failedSources.map { "\($0.key):\($0.value)" }.joined(separator: ", ") }
        meta["totalCandidates"] = "\(events.count)"
        return meta
    }
}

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
    @Published public var pendingNotificationDedupeKey: String? = nil
    @Published public var recentProcessedEvents: [ProcessedEvent] = []
    @Published var urlFetcher: URLFetcherService?

    private let mainActorWatchdog = MainActorWatchdog(thresholdSeconds: 8)
    private var notificationObserverTokens: [NSObjectProtocol] = []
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
    var dataSources: [DataSource]
    public internal(set) var healthDataSource: HealthDataSource? = nil
    let preprocessor = EventPreprocessor()
    let rulesEngine = RulesEngine()
    let notificationService: NotificationService
    public var unifiedStorage: UnifiedStorageService?
    public let unifiedNotificationService: UnifiedNotificationService
    public var candidateQueue: CandidateQueue?
    public var notificationStore: NotificationStore?
    public var notificationManager: NotificationManager?
    public var conversationStore: ConversationStore?
    lazy var scheduler: Scheduler = Scheduler(container: self, preprocessor: preprocessor, rules: rulesEngine)

    /// What the phone itself knows of the coming days. Web sources have their own schedule.
    public func fetchEventsFromDataSources(pastWindow: TimeInterval = 7 * 24 * 3600, futureWindow: TimeInterval = 7 * 24 * 3600) async -> DataSourceFetchSummary {
        let now = Date()
        let snapshot = dataSources
        var allEvents: [RawEvent] = []
        var perSourceCounts: [String: Int] = [:]
        var failedSources: [String: String] = [:]

        await withTaskGroup(of: (String, [RawEvent], String?).self) { group in
            for ds in snapshot {
                group.addTask {
                    let name = String(describing: type(of: ds))
                    let dsRange = Self.dateRange(for: ds, anchor: now, pastWindow: pastWindow, futureWindow: futureWindow)
                    do { return (name, try await ds.fetchEvents(in: dsRange), nil) }
                    catch let e as DataSourceError { return (name, [], e.errorDescription ?? e.localizedDescription) }
                    catch { return (name, [], error.localizedDescription) }
                }
            }
            for await (name, events, error) in group {
                allEvents.append(contentsOf: events)
                perSourceCounts[name] = events.count
                if let error { failedSources[name] = error }
            }
        }

        let summary = DataSourceFetchSummary(events: allEvents, perSourceCounts: perSourceCounts, failedSources: failedSources)
        logger.log(.info, "ServiceContainer", "Fetched data sources for summary", metadata: summary.metadata)
        return summary
    }

    nonisolated private static func dateRange(for source: DataSource, anchor: Date, pastWindow: TimeInterval, futureWindow: TimeInterval) -> DateInterval {
        if source is HealthDataSource { return DateInterval(start: anchor.addingTimeInterval(-pastWindow), end: anchor) }
        if source is ContactsDataSource || source is CalendarsDataSource || source is RemindersDataSource {
            return DateInterval(start: anchor, end: anchor.addingTimeInterval(futureWindow))
        }
        return DateInterval(start: anchor.addingTimeInterval(-pastWindow), end: anchor.addingTimeInterval(futureWindow))
    }

    init(applicationRuntime suppliedApplicationRuntime: IOSApplicationRuntime? = nil, chatMemoryProfileStore: ChatMemoryProfileStore? = nil) {
        let isRunningUnitTests = Self.isRunningUnitTests
        let applicationRuntime = Self.resolveApplicationRuntime(suppliedApplicationRuntime)
        self.applicationRuntime = applicationRuntime
        if !isRunningUnitTests { mainActorWatchdog.setStage("init:start"); mainActorWatchdog.start(logger: Logger.shared) }

        let logger = Logger()
        self.modelDownloader = ModelDownloader(logger: logger)
        self.dataSources = [ContactsDataSource(), CalendarsDataSource(), RemindersDataSource()]
        self.notificationService = NotificationService(logger: logger)
        self.unifiedNotificationService = DefaultUnifiedNotificationService(center: UNUserNotificationCenter.current())

        // Earlier versions kept a daily summary of the calendar here. Nothing reads it any more.
        for key in ["cached_daily_summaries", "last_summary_date"] { UserDefaults.standard.removeObject(forKey: key) }

        do { self.candidateQueue = try CandidateQueue() }
        catch { logger.log(.error, "ServiceContainer", "Failed to initialize CandidateQueue", metadata: ["error": error.localizedDescription]) }
        do { self.unifiedStorage = try FileBasedUnifiedStorage() }
        catch { logger.log(.error, "ServiceContainer", "Failed to initialize FileBasedUnifiedStorage", metadata: ["error": error.localizedDescription]) }
        let localStorage: LocalJSONStorage?
        do { localStorage = try LocalJSONStorage() }
        catch { localStorage = nil; logger.log(.error, "ServiceContainer", "Failed to initialize LocalJSONStorage", metadata: ["error": error.localizedDescription]) }
        self.localJSONStorage = localStorage
        self.dataManager = DataManager(logger: logger, localJSONStorage: localStorage)

        do { self.notificationStore = try FileBasedNotificationStore() }
        catch {
            logger.log(.warn, "ServiceContainer", "File-based notification store unavailable, falling back to in-memory", metadata: ["error": error.localizedDescription])
            self.notificationStore = InMemoryNotificationStore()
        }
        self.notificationManager = notificationStore.map(NotificationManager.init(store:)) ?? NotificationManager()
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
        Task { await notificationService.setupNotificationCategories() }

        if !Self.isSimulator {
            Task { @MainActor in
                self.mainActorWatchdog.setStage("startup:notificationSettings")
                let s = await UNUserNotificationCenter.current().notificationSettings()
                self.logger.log(.info, "ServiceContainer", "Notification settings", metadata: [
                    "authorizationStatus": "\(s.authorizationStatus.rawValue)",
                    "alertSetting": s.alertSetting == .enabled ? "enabled" : "disabled",
                    "badgeSetting": s.badgeSetting == .enabled ? "enabled" : "disabled",
                    "soundSetting": s.soundSetting == .enabled ? "enabled" : "disabled"
                ])
                self.mainActorWatchdog.setStage("startup:notificationSettings:done")
            }
        } else {
            mainActorWatchdog.setStage("startup:notificationSettings:skipped-simulator")
        }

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

        DispatchQueue.main.async { [weak self] in
            if let store = self?.unifiedStorage as? FileBasedUnifiedStorage {
                let apply: @MainActor ([ProcessedEvent]) -> Void = { [weak self] in self?.recentProcessedEvents = $0 }
                Task.detached(priority: .utility) { await apply((try? await store.fetchProcessedEventsAsync(limit: nil)) ?? []) }
            }
            Task { @MainActor in
                self?.mainActorWatchdog.setStage("startup:drainAndReplayCandidates")
                await self?.drainAndReplayCandidates()
                self?.mainActorWatchdog.setStage("startup:drainAndReplayCandidates:done")
            }
        }

        mainActorWatchdog.setStage("init:done")
        registerNotificationObservers()
    }

    deinit { notificationObserverTokens.forEach(NotificationCenter.default.removeObserver) }

    private func registerNotificationObservers() {
        let center = NotificationCenter.default
        notificationObserverTokens.append(center.addObserver(forName: .init("com.nola.notification.response"), object: nil, queue: .main) { [weak self] note in
            MainActor.assumeIsolated {
                guard let self else { return }
                if let info = note.userInfo {
                    if let key = (info["dedupeKey"] as? String) ?? (info["eventId"] as? String) ?? (info["id"] as? String) {
                        self.pendingNotificationDedupeKey = key
                    }
                    self.markTappedNotificationAsRead(info: info, dedupeFromResult: nil)
                    self.logger.log(.info, "ServiceContainer", "Notification tap received", metadata: Dictionary(uniqueKeysWithValues: info.map { ("\($0.key)", "\($0.value)") }))
                }
            }
        })
        notificationObserverTokens.append(center.addObserver(forName: .init("com.nola.notification.open"), object: nil, queue: .main) { [weak self] note in
            MainActor.assumeIsolated {
                guard let self, let info = note.userInfo else { return }
                if let key = (info["dedupeKey"] as? String) ?? (info["id"] as? String) { self.pendingNotificationDedupeKey = key }
            }
        })
    }

    @MainActor
    private func markTappedNotificationAsRead(info: [AnyHashable: Any], dedupeFromResult: String?) {
        let keys = Set([info["id"] as? String, info["dedupeKey"] as? String, dedupeFromResult, info["eventId"] as? String]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty })
        var marked = 0
        for key in keys {
            do { marked += try notificationManager?.markMatchingAsRead(key: key) ?? 0 }
            catch { logger.log(.debug, "ServiceContainer", "Failed to mark tapped notification as read", metadata: ["key": key, "error": error.localizedDescription]) }
        }
        if marked > 0 { logger.log(.info, "ServiceContainer", "Marked tapped notification as read", metadata: ["count": "\(marked)"]) }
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

    @MainActor
    public func drainAndReplayCandidates() async {
        guard let batches = candidateQueue?.drainAll(), !batches.isEmpty else { return }
        for (reqId, events) in batches {
            for event in events {
                let date = event.start.flatMap(AppleJSONCodec.parseISO8601Date) ?? event.due.flatMap(AppleJSONCodec.parseISO8601Date)
                let ok = await unifiedNotificationService.scheduleNotification(for: event, at: date)
                logger.log(ok ? .info : .warn, "ServiceContainer", ok ? "Replayed candidate" : "Notification was deduplicated or could not be scheduled during replay", metadata: ["reqId": reqId, "dedupeKey": event.dedupeKey])
                rulesEngine.markSent(event.dedupeKey)
            }
        }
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

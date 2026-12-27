// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Combine
@preconcurrency import UserNotifications

nonisolated enum IOSContainerCloudConfigurationFailure: String, Error {
    case profile, credential, parameters, providerValidation
}

@MainActor enum IOSContainerCloudConfiguration {
    static func prepare(
        selected: ModelInfo?,
        resolve: @MainActor (ModelInfo) throws -> IOSResolvedCloudRunProfile = ModelSelectionManager.resolvedCloudProfileForRun
    ) throws -> OpenAIProvider.Config {
        guard let selected, !selected.isLocal, !selected.isWebBackend else { throw IOSContainerCloudConfigurationFailure.profile }
        let resolved: IOSResolvedCloudRunProfile
        do { resolved = try resolve(selected) }
        catch is IOSCloudRunCredentialResolutionError { throw IOSContainerCloudConfigurationFailure.credential }
        catch is IOSCloudCredentialError { throw IOSContainerCloudConfigurationFailure.credential }
        catch { throw IOSContainerCloudConfigurationFailure.profile }
        let parameters: ModelParameters
        do { parameters = try ModelParameters.decodeProfile(resolved.parametersJSON) }
        catch { throw IOSContainerCloudConfigurationFailure.parameters }
        do {
            var configuration = try IOSConversationRunConfiguration.directCloudProviderConfig(
                model: resolved.model, parameters: parameters,
                reasoningSelection: resolved.reasoningSelection, reasoningTier: resolved.reasoningTier
            )
            configuration.reasoningSummarySupported = resolved.reasoningSummarySupported
            return configuration
        } catch { throw IOSContainerCloudConfigurationFailure.providerValidation }
    }
}

private struct IOSPromptTemplatePersistence: PromptTemplatePersistence {
    let store: IOSApplicationRuntime?

    func load() throws -> PromptTemplateSnapshot? {
        guard let store else { throw PromptTemplateReadError.unavailable }
        guard let setting = try store.productSetting(key: "prompt.templates") else { return nil }
        return try AppleJSONCodec.decoder.decode(PromptTemplateSnapshot.self, from: Data(setting.valueJSON.utf8))
    }

    func save(_ snapshot: PromptTemplateSnapshot) throws {
        guard let store else { throw PromptTemplateReadError.unavailable }
        guard let valueJSON = String(data: try AppleJSONCodec.encoder.encode(snapshot), encoding: .utf8) else { throw PromptTemplateReadError.unavailable }
        _ = try store.putProductSetting(key: "prompt.templates", valueJSON: valueJSON, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
    }
}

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

public enum URLFetchPolicy: Equatable { case none, allEnabled, scheduledOnly }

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

    @Published var llmClient: LLMClient
    @Published var logger = Logger()
    @Published var medicationService: MedicationService?
    @Published var healthDataSourceEnabled = false
    @Published var chatManager: ChatManager!
    @Published public var pendingNotificationDedupeKey: String? = nil
    @Published public var recentProcessedEvents: [ProcessedEvent] = []
    @Published var urlFetcher: URLFetcherService?
    @Published var promptTemplates: PromptTemplateService?
    @Published var useLocalModel = false
    @Published var localModelStatus: LocalModelStatus? = nil
    @Published var baseURLString = "https://api-inference.modelscope.cn/v1"
    @Published var apiKey = ""
    @Published var model = "deepseek-ai/DeepSeek-V3.2"

    enum LocalModelStatus { case checking, available, notAvailable, downloadRequired }

    private let mainActorWatchdog = MainActorWatchdog(thresholdSeconds: 8)
    private var notificationObserverTokens: [NSObjectProtocol] = []
    private var cancellables = Set<AnyCancellable>()
    private var lastConfigSignature: String? = nil
    private var lastCloudConfiguration: OpenAIProvider.Config?
    var configurationModel: ModelInfo?
    private var isReconfiguring = false

    let modelDownloader: ModelDownloader
    let applicationRuntime: IOSApplicationRuntime
    let archiveDaysControl = ApplePreferenceControl(
        AppleDirectoryPreferences.days,
        initial: UserDefaults.standard.object(forKey: IOSConversationOrganizationStore.autoArchiveDaysKey) as? Int,
        normalize: { CorePresentationPolicy.archiveDays($0) }
    )
    let dataManager: DataManager
    let localJSONStorage: LocalJSONStorage?
    let summaryStorage = SummaryStorageService()
    let chatMemoryProfileStore: ChatMemoryProfileStore
    var dataSources: [DataSource] { didSet { contextManager?.dataSources = dataSources } }
    public internal(set) var healthDataSource: HealthDataSource? = nil
    let preprocessor = EventPreprocessor()
    let rulesEngine = RulesEngine()
    let notificationService: NotificationService
    public var unifiedStorage: UnifiedStorageService?
    public var dataTransformer: DataTransformationService?
    public let unifiedNotificationService: UnifiedNotificationService
    public var candidateQueue: CandidateQueue?
    public var notificationStore: NotificationStore?
    public var notificationManager: NotificationManager?
    public var conversationStore: ConversationStore?
    public var contextManager: ContextManager?
    lazy var scheduler: Scheduler = Scheduler(container: self, preprocessor: preprocessor, rules: rulesEngine)

    public func fetchEventsFromDataSources(pastWindow: TimeInterval = 7 * 24 * 3600, futureWindow: TimeInterval = 7 * 24 * 3600, urlFetchPolicy: URLFetchPolicy = .allEnabled) async -> DataSourceFetchSummary {
        let now = Date()
        let urlRange = DateInterval(start: now.addingTimeInterval(-pastWindow), end: now.addingTimeInterval(futureWindow))
        let snapshot = dataSources
        var allEvents: [RawEvent] = []
        var perSourceCounts: [String: Int] = [:]
        var failedSources: [String: String] = [:]

        if urlFetchPolicy != .none, let fetcher = urlFetcher {
            let sources = urlFetchPolicy == .allEnabled ? fetcher.sources.filter(\.enabled) : fetcher.sources.filter { fetcher.shouldFetchNow($0) }
            if !sources.isEmpty {
                await withTaskGroup(of: (URLDataSource, [RawEvent]?, String?).self) { group in
                    for src in sources {
                        group.addTask {
                            do { return (src, try await fetcher.fetchEvents(from: src), nil) }
                            catch { return (src, nil, error.localizedDescription) }
                        }
                    }
                    for await (src, evs, err) in group {
                        if let evs {
                            let filtered = evs.filter { $0.date.map(urlRange.contains) ?? true }
                            allEvents.append(contentsOf: filtered)
                            perSourceCounts["URL:\(src.name)"] = filtered.count
                        } else {
                            perSourceCounts["URL:\(src.name)"] = 0
                            if let err { failedSources["URL:\(src.name)"] = err }
                        }
                    }
                }
            }
        }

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
        self.dataTransformer = DefaultDataTransformationService()
        self.unifiedNotificationService = DefaultUnifiedNotificationService(center: UNUserNotificationCenter.current())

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
            let convStore = try LocalConversationStore(applicationRuntime: applicationRuntime)
            self.conversationStore = convStore
            let cm = DefaultContextManager(store: convStore, profileStore: self.chatMemoryProfileStore)
            cm.localJSONStorage = self.localJSONStorage
            cm.dataSources = self.dataSources
            self.contextManager = cm
        } catch {
            logger.log(.error, "ServiceContainer", "Failed to initialize ConversationStore/ContextManager", metadata: ["error": error.localizedDescription])
        }

        if !isRunningUnitTests {
            self.urlFetcher = URLFetcherService(logger: logger, maxURLs: ClientConfig.shared.effectiveURLLimit(), maxHistoryEntries: 90, userDefaults: UserDefaults.standard, applicationRuntime: applicationRuntime)
            self.promptTemplates = PromptTemplateService(logger: logger, persistence: IOSPromptTemplatePersistence(store: applicationRuntime))
            self.medicationService = MedicationService(logger: logger)
        }
        self.llmClient = ModelService(provider: PlaceholderLocalProvider.shared)
        self.dataManager.attachCanonicalServices(applicationRuntime: applicationRuntime, conversationStore: self.conversationStore, promptTemplates: self.promptTemplates)

        if !isRunningUnitTests {
            loadInitialConfig()
            if ModelSelectionManager.getLastSelectedModel()?.isLocal == true { useLocalModel = true }
            reconfigureIfPossible()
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

        Task {
            if Self.isSimulator {
                await MainActor.run { self.mainActorWatchdog.setStage("startup:checkLocalModelAvailability:skipped-simulator") }
            } else if !self.useLocalModel {
                await MainActor.run { self.mainActorWatchdog.setStage("startup:checkLocalModelAvailability:skipped-not-enabled") }
            } else {
                await MainActor.run { self.mainActorWatchdog.setStage("startup:checkLocalModelAvailability") }
                await checkLocalModelAvailability()
                await MainActor.run { self.mainActorWatchdog.setStage("startup:checkLocalModelAvailability:done") }
            }
        }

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
            if let dm = self?.contextManager as? DefaultContextManager, let client = self?.llmClient {
                dm.llmClient = client; dm.urlFetcher = self?.urlFetcher
                dm.dataSources = self?.dataSources; dm.localJSONStorage = self?.localJSONStorage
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
        notificationObserverTokens.append(center.addObserver(forName: .init("com.nola.external.candidates"), object: nil, queue: .main) { [weak self] note in
            MainActor.assumeIsolated { self?.handleExternalCandidateNotification(note) }
        })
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

    @MainActor
    private func handleExternalCandidateNotification(_ note: Notification) {
        guard let raw = note.userInfo?["candidates"] else { return }
        do {
            let items: [SummaryItem]
            if let data = raw as? Data { items = try AppleJSONCodec.decoder.decode([SummaryItem].self, from: data) }
            else if let arr = raw as? [[String: Any]] { items = try AppleJSONCodec.decoder.decode([SummaryItem].self, from: JSONSerialization.data(withJSONObject: arr)) }
            else { return }
            guard let queue = candidateQueue else { return }
            let events = dataTransformer?.transform(modelOutput: ModelOutput(items: items, explain: nil), sourceId: "external_integration", sourceType: .manual)
                ?? items.map { ProcessedEvent(id: UUID().uuidString, source: .reminder, sourceType: .manual, sourceId: "external_integration", title: $0.text, date: nil, start: nil, due: nil, priority: $0.priority, tags: nil, dedupeKey: $0.dedupeKey, provenance: nil, metadata: [:], notes: nil, hash: $0.text.hashValue) }
            queue.enqueue(events)
            logger.log(.info, "ServiceContainer", "Enqueued external candidate events for replay", metadata: ["count": "\(events.count)"])
        } catch {
            logger.log(.error, "ServiceContainer", "Failed to parse external candidates", metadata: ["error": error.localizedDescription])
        }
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

    private func resetToPlaceholderProvider() {
        if let service = llmClient as? ModelService { service.usePlaceholderProvider() }
        else { llmClient = ModelService(provider: PlaceholderLocalProvider.shared) }
    }

    func reconfigureIfPossible(selectedModel: ModelInfo? = nil) {
        guard !isReconfiguring else { return }
        if let selectedModel { configurationModel = selectedModel }
        let selected = configurationModel ?? (try? ModelSelectionManager.lastSelectedModel(using: applicationRuntime))
        if !useLocalModel && selected?.isWebBackend != true {
            isReconfiguring = true; defer { isReconfiguring = false }
            guard let selected else {
                resetToPlaceholderProvider(); lastCloudConfiguration = nil; lastConfigSignature = nil; return
            }
            do {
                let config = try IOSContainerCloudConfiguration.prepare(selected: selected) {
                    try ModelSelectionManager.resolvedCloudProfileForRun($0, using: self.applicationRuntime)
                }
                guard lastCloudConfiguration != config else { return }
                if let service = llmClient as? ModelService { try service.useOpenAIProvider(config: config) }
                else { llmClient = ModelService(provider: OpenAIProvider(config: config)) }
                lastCloudConfiguration = config; lastConfigSignature = nil
            } catch {
                resetToPlaceholderProvider(); lastCloudConfiguration = nil; lastConfigSignature = nil
                let stage = (error as? IOSContainerCloudConfigurationFailure)?.rawValue ?? "unknown"
                logger.log(.warn, "config", "Cloud configuration rejected at \(stage); provider cleared", metadata: ["modelId": selected.id])
            }
            return
        }
        lastCloudConfiguration = nil

        let desiredSignature: String
        if useLocalModel {
            desiredSignature = "local:true|selected:\(selected?.id ?? "(unknown)")"
        } else if let selected, selected.isWebBackend {
            desiredSignature = "web:\(baseURLString)|tokenHash:\(apiKey.hashValue)|model:\(model)|selected:\(selected.id)|pin:\(selected.tlsCertificateSHA256 ?? "")"
        } else {
            desiredSignature = "remote:\(baseURLString)|apiKeyHash:\(apiKey.hashValue)|model:\(model)|protocol:\(selected?.wireProtocol?.rawValue ?? "chat_completions")"
        }
        guard desiredSignature != lastConfigSignature else { return }

        isReconfiguring = true; defer { isReconfiguring = false }

        if useLocalModel {
            var desiredLMModel: LMModel? = nil
            if let sel = selected, sel.isLocal {
                if let mtype = ModelDownloader.ModelType(rawValue: sel.id), let mlxName = mtype.mlxModelName {
                    desiredLMModel = MLXService.availableModels.first { $0.name == mlxName }
                }
                if desiredLMModel == nil { desiredLMModel = MLXService.availableModels.first { $0.id == sel.id || $0.name == sel.id } }
            }
            if let svc = llmClient as? ModelService { svc.useLocalProvider(model: desiredLMModel) }
            else { llmClient = ModelService(provider: Self.isSimulator ? PlaceholderLocalProvider.shared : LocalProvider(model: desiredLMModel)) }
            logger.log(.info, "config", "Using LocalProvider (local mode)", metadata: ["selectedModel": selected?.id ?? "(none)"])
            lastConfigSignature = desiredSignature
            return
        }

        if let selected, selected.isWebBackend {
            guard let url = URL(string: baseURLString), !apiKey.isEmpty else {
                resetToPlaceholderProvider()
                logger.log(.warn, "config", "Tearing down WebAgentProvider; missing URL or token", metadata: ["baseURLLength": "\(baseURLString.count)", "tokenLength": "\(apiKey.count)"])
                lastConfigSignature = desiredSignature; return
            }
            let config = WebAgentProvider.Config(
                baseURL: url, token: apiKey, model: model,
                pinnedCertificateSHA256: selected.tlsCertificateSHA256,
                expectedHostId: ModelSelectionManager.pairedWebHostIdentity(for: url)
            )
            if let svc = llmClient as? ModelService { svc.useWebAgentProvider(config: config) }
            else { llmClient = ModelService(provider: WebAgentProvider(config: config)) }
            logger.log(.info, "config", "Configured WebAgentProvider", metadata: ["baseURL": url.absoluteString, "model": model])
            lastConfigSignature = desiredSignature
        }
    }

    @MainActor
    func checkLocalModelAvailability() async {
        localModelStatus = .checking
        let downloaded = modelDownloader.computeDownloadedModels()
        modelDownloader.applyDownloadedModels(downloaded)
        localModelStatus = downloaded.isEmpty ? .downloadRequired : .available
    }

    private func loadInitialConfig() {
        if let dataURL = KeychainService.read(service: "nola.llm", account: "baseURL"), let savedURL = String(data: dataURL, encoding: .utf8),
           let dataKey = KeychainService.read(service: "nola.llm", account: "apiKey"), let savedKey = String(data: dataKey, encoding: .utf8) {
            baseURLString = savedURL; apiKey = savedKey
        } else {
            baseURLString = "https://api-inference.modelscope.cn/v1"; apiKey = ""
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Makes the canonical Nola Store the durable source for macOS chat transcripts.

import Foundation
import Observation

nonisolated enum MacPermissionConfigurationOwnerFacts: Sendable {
    case inactive
    case local(runID: String)
    case remote(MacRemoteSubmissionIdentity)
}

/// Presentation reads inherit cancellation without cancelling the Agent Run.
/// A synchronous service call already in progress must drain; cancellation
/// prevents subsequent read stages and publication of its now-unwanted result.
nonisolated enum MacConversationReadTask {
    static func run<Value: Sendable>(
        priority: TaskPriority = .userInitiated,
        _ operation: @escaping @Sendable () throws -> Value
    ) async throws -> Value {
        try Task.checkCancellation()
        let worker = Task.detached(priority: priority) {
            try Task.checkCancellation()
            let value = try operation()
            try Task.checkCancellation()
            return value
        }
        return try await withTaskCancellationHandler {
            let value = try await worker.value
            try Task.checkCancellation()
            return value
        } onCancel: {
            worker.cancel()
        }
    }
}

nonisolated enum MacConversationProjectionPresentationPolicy {
    /// Canonical revisions remain individually durable. The view waits one or
    /// two display frames before materializing the newest snapshot so bursts of
    /// adjacent revisions produce one SwiftUI invalidation.
    static func coalescingMilliseconds(isActive: Bool) -> Int {
        isActive ? 32 : 0
    }
}

/// Subscription failures do not terminate a Run. Back off reads while preserving
/// cancellation, and report repeated identical failures only once per streak.
nonisolated struct MacProjectionSubscriptionRetryPolicy {
    private(set) var failureCount = 0
    private var lastFailure: String?

    mutating func reset() {
        failureCount = 0
        lastFailure = nil
    }

    mutating func failed(_ signature: String) -> (milliseconds: Int, shouldLog: Bool) {
        let shouldLog = lastFailure != signature
        lastFailure = signature
        failureCount = min(failureCount + 1, 5)
        return (min(250 * (1 << failureCount), 5_000), shouldLog)
    }
}

/// View-local history state. Canonical content and membership come exclusively
/// from Application window queries, never from filtering whole-session events.
@MainActor
@Observable
final class MacConversationWindowModel {
    private let store: MacApplicationPort
    private var generation: UInt64 = 0
    private typealias PreparedWindow = (window: MacCanonicalConversationWindow, messages: [MacChatMessage])
    private struct PendingLoad {
        let conversationID: String
        let beforeOrdinal: Int64?
        let generation: UInt64
        let task: Task<PreparedWindow, Error>
    }
    @ObservationIgnored private var pendingLoad: PendingLoad?
    private var requestedBeforeOrdinal: Int64?
    private(set) var conversationID: String?
    private(set) var window: MacCanonicalConversationWindow? {
        didSet {
            let hasMore = window?.hasMore == true
            if hasEarlierMessages != hasMore { hasEarlierMessages = hasMore }
            let ordinal = window?.beforeOrdinal
            if oldestMessageOrdinal != ordinal { oldestMessageOrdinal = ordinal }
        }
    }
    private(set) var messages: [MacChatMessage] = []
    private(set) var isLoading = false

    // Navigation observes only page boundaries, not every canonical cursor,
    // metadata or context update of this potentially large window.
    private(set) var hasEarlierMessages = false
    private(set) var oldestMessageOrdinal: Int64?
    var isViewingHistory: Bool { requestedBeforeOrdinal != nil }

    /// Diagnostic correlation only; not a new revision or UI-visible frame.
    var projectionMeasurementCursor: MacProjectionApplyMeasurement.Cursor? {
        guard let window else { return nil }
        return .init(generation: generation, eventSequence: window.eventSequence,
            projectionRevision: window.projection.revision)
    }

    init(store: MacApplicationPort) {
        self.store = store
    }

    func select(conversationID: String) async throws {
        try await load(conversationID: conversationID, beforeOrdinal: nil)
    }

    func loadEarlier() async throws {
        guard !isLoading, let conversationID,
              let window, window.hasMore, let beforeOrdinal = window.beforeOrdinal else { return }
        try await load(conversationID: conversationID, beforeOrdinal: beforeOrdinal)
    }

    func returnToLatest() async throws {
        guard let conversationID else { return }
        try await load(conversationID: conversationID, beforeOrdinal: nil)
    }

    func locateCompactionSource(
        request: MacCompactionSourceRequest
    ) async -> MacCompactionSourceNavigator.Outcome {
        guard !isLoading, !request.sourceItemIDs.isEmpty,
              let conversationID, request.conversationID == conversationID,
              request.matches(conversationID: conversationID, messages: messages),
              let initialWindow = window else {
            return .readError
        }
        let expectedGeneration = generation
        let expectedRevision = initialWindow.projection.revision
        let expectedEventSequence = initialWindow.eventSequence
        isLoading = true
        defer {
            if generation == expectedGeneration { isLoading = false }
        }
        let initialRequest = requestedBeforeOrdinal
        var loadedPages: [Int64: PreparedWindow] = [:]
        let initialPage = MacCompactionSourceNavigator.Page(
            requestedBeforeOrdinal: initialRequest,
            beforeOrdinal: initialWindow.beforeOrdinal,
            hasMore: initialWindow.hasMore,
            messages: messages
        )
        let store = store
        let outcome = await MacCompactionSourceNavigator.locate(
            sourceItemIDs: request.sourceItemIDs,
            initialPage: initialPage
        ) { beforeOrdinal in
            let prepared = try await Task.detached(priority: .userInitiated) {
                try Task.checkCancellation()
                let loaded = try store.loadConversationWindow(
                    conversationID, beforeOrdinal: beforeOrdinal
                )
                try Task.checkCancellation()
                guard loaded.projection.revision == expectedRevision,
                      loaded.eventSequence == expectedEventSequence else {
                    throw MacCompactionSourceNavigator.LoadError.snapshotChanged
                }
                let projected = try MacCanonicalConversationRepository.projectMessages(loaded, databaseURL: store.databaseURL)
                return (window: loaded, messages: projected)
            }.value
            loadedPages[beforeOrdinal] = prepared
            return MacCompactionSourceNavigator.Page(
                requestedBeforeOrdinal: beforeOrdinal,
                beforeOrdinal: prepared.window.beforeOrdinal,
                hasMore: prepared.window.hasMore,
                messages: prepared.messages
            )
        }
        guard generation == expectedGeneration, self.conversationID == conversationID else {
            return .cancelled
        }
        if case let .found(_, page) = outcome,
           let request = page.requestedBeforeOrdinal,
           let prepared = loadedPages[request] {
            requestedBeforeOrdinal = request
            window = prepared.window
            if messages != prepared.messages { messages = prepared.messages }
        }
        return outcome
    }

    private func runDetachedQuery<Value: Sendable>(
        priority: TaskPriority,
        _ body: @escaping @Sendable (MacApplicationPort, MacApplicationQueryCancellation) async throws -> Value
    ) async throws -> Value {
        let store = store, cancellation = MacApplicationQueryCancellation()
        let task = Task.detached(priority: priority) { try await body(store, cancellation) }
        return try await withTaskCancellationHandler { try await task.value } onCancel: { cancellation.cancel(); task.cancel() }
    }

    @discardableResult
    func refreshIfChanged(waitMilliseconds: Int = 0, coalescingMilliseconds: Int = 0) async throws -> Bool {
        guard !isLoading, let conversationID, let window else { return false }
        let expectedGeneration = generation
        let measurement = MacProjectionApplyMeasurement.begin(session: conversationID, stage: .windowRefresh, generation: expectedGeneration)
        var measurementOutcome = MacProjectionApplyMeasurement.Outcome.failed
        defer {
            MacProjectionApplyMeasurement.finish(measurement,
                outcome: generation != expectedGeneration ? .discarded : (Task.isCancelled ? .cancelled : measurementOutcome),
                cursor: projectionMeasurementCursor)
        }
        let beforeOrdinal = requestedBeforeOrdinal
        let updated: PreparedWindow? = try await runDetachedQuery(priority: .utility) { store, queryCancellation in
            if waitMilliseconds > 0 {
                let sequence = try store.waitForConversationProjectionCursor(conversationID, afterSequence: window.eventSequence, waitMilliseconds: waitMilliseconds, cancellation: queryCancellation)
                guard sequence > window.eventSequence else { return nil }
            }
            let delay = min(max(0, coalescingMilliseconds), 100)
            if delay > 0 {
                try await Task.sleep(for: .milliseconds(delay))
                // Wait before reading so one projection covers the entire burst.
                try await MacTranscriptScrollActivity.yieldToScroll(in: conversationID)
            }
            try Task.checkCancellation()
            guard let updated = try store.loadConversationWindowUpdate(conversationID, afterSequence: window.eventSequence, beforeOrdinal: beforeOrdinal) else { return nil }
            try Task.checkCancellation()
            let messages = try MacCanonicalConversationRepository.projectMessages(updated, databaseURL: store.databaseURL)
            try Task.checkCancellation()
            return (window: updated, messages: messages)
        }
        try Task.checkCancellation()
        guard generation == expectedGeneration, self.window?.eventSequence == window.eventSequence else { measurementOutcome = .discarded; return false }
        guard let updated else { measurementOutcome = .unchanged; return false }
        self.window = updated.window
        if messages != updated.messages { messages = updated.messages }
        measurementOutcome = .applied
        return true
    }

    func readOriginalText(_ reference: MacCanonicalConversationWindow.DeferredTextPart, offsetBytes: UInt64) async throws -> MacCanonicalTextRange {
        guard let conversationID, window?.deferredTextParts.contains(reference) == true else { throw MacApplicationServiceError.invalidResponse }
        let expectedGeneration = generation
        let range = try await runDetachedQuery(priority: .userInitiated) { store, queryCancellation in
            try Task.checkCancellation()
            return try store.readConversationTextRange(conversationID, messageID: reference.messageID, partID: reference.partID, offsetBytes: offsetBytes, cancellation: queryCancellation)
        }
        try Task.checkCancellation()
        guard generation == expectedGeneration, self.conversationID == conversationID, window?.deferredTextParts.contains(reference) == true else { throw CancellationError() }
        guard range.totalUTF8Bytes == reference.totalUTF8Bytes else { throw MacApplicationServiceError.invalidResponse }
        return range
    }

    private func load(conversationID: String, beforeOrdinal: Int64?) async throws {
        let request: PendingLoad
        if let pendingLoad,
           pendingLoad.conversationID == conversationID,
           pendingLoad.beforeOrdinal == beforeOrdinal {
            request = pendingLoad
        } else {
            pendingLoad?.task.cancel()
            generation &+= 1
            let store = store
            request = PendingLoad(
                conversationID: conversationID, beforeOrdinal: beforeOrdinal,
                generation: generation,
                task: Task.detached(priority: .userInitiated) {
                    try Task.checkCancellation()
                    let window = try store.loadConversationWindow(conversationID, beforeOrdinal: beforeOrdinal)
                    try Task.checkCancellation()
                    let messages = try MacCanonicalConversationRepository.projectMessages(window, databaseURL: store.databaseURL)
                    try Task.checkCancellation()
                    return (window: window, messages: messages)
                }
            )
            pendingLoad = request
        }
        let expectedGeneration = request.generation
        let measurement = MacProjectionApplyMeasurement.begin(session: conversationID,
            stage: .windowLoad, generation: expectedGeneration)
        var measurementOutcome = MacProjectionApplyMeasurement.Outcome.failed
        defer {
            MacProjectionApplyMeasurement.finish(measurement,
                outcome: generation != expectedGeneration ? .discarded : (Task.isCancelled ? .cancelled : measurementOutcome),
                cursor: projectionMeasurementCursor)
        }
        if self.conversationID != conversationID {
            self.conversationID = conversationID
            window = nil
            messages = []
            requestedBeforeOrdinal = nil
        }
        isLoading = true
        defer {
            if generation == expectedGeneration {
                isLoading = false
                pendingLoad = nil
            }
        }
        let loaded = try await request.task.value
        try Task.checkCancellation()
        guard generation == expectedGeneration else {
            measurementOutcome = .discarded
            throw CancellationError()
        }
        requestedBeforeOrdinal = beforeOrdinal
        window = loaded.window
        if messages != loaded.messages { messages = loaded.messages }
        measurementOutcome = .applied
    }
}

struct MacStoredConversation: Codable, Sendable {
    let conversation: MacConversation
    let messages: [MacChatMessage]
    let knowledge: MacConversationKnowledge?
    let estimatedUsedTokens: Int?
    let contextUsage: MacCanonicalConversationProjectionV1.ContextUsage?

    init(
        conversation: MacConversation,
        messages: [MacChatMessage],
        knowledge: MacConversationKnowledge? = nil,
        estimatedUsedTokens: Int? = nil,
        contextUsage: MacCanonicalConversationProjectionV1.ContextUsage? = nil
    ) {
        self.conversation = conversation
        self.messages = messages
        self.knowledge = knowledge
        self.estimatedUsedTokens = estimatedUsedTokens
        self.contextUsage = contextUsage
    }
}

@MainActor
final class MacCanonicalConversationRepository {
    private struct StoredMetadata: Codable {
        enum CodingKeys: String, CodingKey, CaseIterable {
            case version, isPinned, promptTemplateID, promptTemplateSelectionIsExplicit
            case modelSelectionID, executionHostRawValue, responseStyleRawValue
            case modelOverrides, contextLimitOverride, memoryEnabledOverride, retrievalEnabledOverride
            case executionBackendRawValue, permissionModeRawValue, externalExecutionSessionIDs
            case externalExecutionModelIDs, externalExecutionModelProviderIDs, browserSnapshot, knowledge
            case botId, botName, botAvatarColor, botAvatarImage, botModelOverride, botReasoningEffort, botEnabled
        }
        let version: Int
        var isPinned: Bool
        var promptTemplateID: UUID?
        var promptTemplateSelectionIsExplicit: Bool?
        var modelSelectionID: String?
        var executionHostRawValue: String?
        var responseStyleRawValue: String?
        var modelOverrides: [String: MacConversationModelOverride]?
        var contextLimitOverride: Int?
        var memoryEnabledOverride: Bool?
        var retrievalEnabledOverride: Bool?
        var executionBackendRawValue: String?
        var permissionModeRawValue: String?
        var externalExecutionSessionIDs: [String: String]?
        var externalExecutionModelIDs: [String: String]?
        var externalExecutionModelProviderIDs: [String: String]?
        var browserSnapshot: MacConversationBrowserSnapshot?
        var knowledge: MacConversationKnowledge?
        var botId: String?
        var botName: String?
        var botAvatarColor: String?
        var botAvatarImage: String?
        var botModelOverride: String?
        var botReasoningEffort: String?
        var botEnabled: Bool?

        init(conversation: MacConversation, knowledge: MacConversationKnowledge?) {
            version = 1
            isPinned = conversation.isPinned
            promptTemplateID = conversation.promptTemplateID
            promptTemplateSelectionIsExplicit = conversation.promptTemplateSelectionIsExplicit
            modelSelectionID = conversation.modelSelectionID
            executionHostRawValue = conversation.executionHostRawValue
            responseStyleRawValue = conversation.responseStyleRawValue
            modelOverrides = conversation.modelOverrides
            contextLimitOverride = conversation.contextLimitOverride
            memoryEnabledOverride = conversation.memoryEnabledOverride
            retrievalEnabledOverride = conversation.retrievalEnabledOverride
            executionBackendRawValue = conversation.executionBackendRawValue
            permissionModeRawValue = conversation.permissionModeRawValue
            externalExecutionSessionIDs = conversation.externalExecutionSessionIDs
            externalExecutionModelIDs = conversation.externalExecutionModelIDs
            externalExecutionModelProviderIDs = conversation.externalExecutionModelProviderIDs
            browserSnapshot = conversation.browserSnapshot
            self.knowledge = knowledge
            botId = conversation.botId
            botName = conversation.botName
            botAvatarColor = conversation.botAvatarColor
            botAvatarImage = conversation.botAvatarImage
            botModelOverride = conversation.botModelOverride
            botReasoningEffort = conversation.botReasoningEffort
            botEnabled = conversation.botEnabled
        }

        func applying(to canonical: MacConversation) -> MacConversation {
            var result = canonical
            result.isPinned = isPinned
            result.promptTemplateID = promptTemplateID
            result.promptTemplateSelectionIsExplicit = promptTemplateSelectionIsExplicit
            result.modelSelectionID = modelSelectionID
            result.executionHostRawValue = executionHostRawValue
            result.responseStyleRawValue = responseStyleRawValue
            result.modelOverrides = modelOverrides
            result.contextLimitOverride = contextLimitOverride
            result.memoryEnabledOverride = memoryEnabledOverride
            result.retrievalEnabledOverride = retrievalEnabledOverride
            result.executionBackendRawValue = executionBackendRawValue
            result.permissionModeRawValue = permissionModeRawValue
            result.externalExecutionSessionIDs = externalExecutionSessionIDs
            result.externalExecutionModelIDs = externalExecutionModelIDs
            result.externalExecutionModelProviderIDs = externalExecutionModelProviderIDs
            result.browserSnapshot = browserSnapshot
            result.botId = botId
            result.botName = botName
            result.botAvatarColor = botAvatarColor
            result.botAvatarImage = botAvatarImage
            result.botModelOverride = botModelOverride
            result.botReasoningEffort = botReasoningEffort
            result.botEnabled = botEnabled
            return result
        }
    }

    private let store: MacApplicationPort
    private let encoder = JSONEncoder()
    private let decoder = JSONDecoder()
    private let metadataQueue: DispatchQueue
    // Historical reads return their payload to the caller, but must not retain
    // a second full transcript solely to reject an older asynchronous result.
    private var projectionSequences: [String: UInt64] = [:]
    /// What each sidebar row looked like when it was last read.
    private var sidebarStamps: [String: String] = [:]
    private var projectionSequenceOrder: [String] = []
    private let maximumTrackedProjectionSequences = 2

    @MainActor func makeConversationPreferences() -> MacConversationPreferences {
        store === MacApplicationPort.shared ? .shared : MacConversationPreferences(store: store)
    }

    func makeDraftRepository() -> MacConversationDraftRepository {
        MacConversationDraftRepository(store: store)
    }

    func makeAgentRoomService() -> MacAgentRoomService {
        MacAgentRoomService(runtime: store)
    }

    @MainActor func makeRoomRoutingService() -> MacRoomRoutingService { MacRoomRoutingService(application: store) }
    @MainActor func agentModelDefaults() throws -> MacCanonicalJSONValue {
        let catalog = try MacChatModelCatalog.load(application: store)
        let resolution = try MacDefaultChatModelStore(application: store).resolve(candidates: catalog.candidates)
        guard case .resolved(let id, _) = resolution,
              let entry = catalog.entries.first(where: { $0.candidate.profileID == id }) else {
            throw MacApplicationPortError.rejected("Choose an available default chat model before creating an assistant")
        }
        return .object(["modelSelectionID": .string(entry.option.id)])
    }

    @MainActor func agentModelOptions() throws -> [MacChatModelOption] {
        try MacChatModelCatalog.load(application: store).entries.filter {
            $0.candidate.allowedForChat && $0.candidate.availability == .available
        }.map(\.option)
    }

    /// Effort controls come only from the selected profile's declared contract.
    /// Inheritance resolves the actual default profile without touching credentials.
    @MainActor func agentReasoningEfforts(modelSelectionID: String) throws -> [String] {
        let catalog = try MacChatModelCatalog.load(application: store)
        let entry: MacChatModelCatalog.Entry?
        if modelSelectionID.isEmpty {
            let resolution = try MacDefaultChatModelStore(application: store).resolve(candidates: catalog.candidates)
            if case .resolved(let id, _) = resolution { entry = catalog.entries.first { $0.candidate.profileID == id } }
            else { entry = nil }
        } else { entry = catalog.entries.first { $0.option.id == modelSelectionID } }
        guard let entry, entry.candidate.availability == .available, !entry.option.isLocal,
              let profile = try store.listModelProfiles().first(where: { $0.id == entry.candidate.profileID }),
              let data = profile.sourceJSON.data(using: .utf8),
              let fields = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let declaration = fields["reasoning"], JSONSerialization.isValidJSONObject(declaration) else { return [] }
        let configuration = try JSONDecoder().decode(MacReasoningConfiguration.self,
            from: JSONSerialization.data(withJSONObject: declaration))
        guard configuration.control == .effort else { return [] }
        return configuration.options.filter { ["none", "minimal", "low", "medium", "high", "xhigh", "max"].contains($0) }
    }

    @MainActor func makeRoomExecutionOwner(contextID: String,
        localRuntime: any MacLocalAgentRuntime, remoteHost: any MacRemoteAgentRunning) -> MacWorkspaceModel {
        MacWorkspaceModel(initialConversationID: contextID, canonicalRepository: self,
            localAgentRuntime: localRuntime, remoteHost: remoteHost, modelApplication: store)
    }

    init(store: MacApplicationPort,
         metadataQueue: DispatchQueue = DispatchQueue(label: "nola.conversation-metadata", qos: .utility)) {
        self.store = store
        self.metadataQueue = metadataQueue
    }

    private func decodeStoredMetadata(_ data: Data) throws -> StoredMetadata {
        guard var object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw MacApplicationPortError.invalidResponse
        }
        // Sparse cross-client settings need only presentation defaults. Invalid
        // execution intent must propagate, never become an empty configuration.
        if object["version"] == nil { object["version"] = 1 }
        if object["isPinned"] == nil { object["isPinned"] = false }
        if object["botId"] == nil, let v = object["bot_id"] { object["botId"] = v }
        if object["botName"] == nil, let v = object["bot_name"] { object["botName"] = v }
        if object["botAvatarColor"] == nil, let v = object["bot_avatar_color"] { object["botAvatarColor"] = v }
        if object["botAvatarImage"] == nil, let v = object["bot_avatar_image"] { object["botAvatarImage"] = v }
        if object["botModelOverride"] == nil, let v = object["bot_model_override"] ?? object["model_override"] { object["botModelOverride"] = v }
        if object["botReasoningEffort"] == nil, let v = object["bot_reasoning_effort"] { object["botReasoningEffort"] = v }
        if object["botEnabled"] == nil, let v = object["bot_enabled"] { object["botEnabled"] = v }
        object.removeValue(forKey: "browserSnapshot")
        for (canonical, local) in Self.configurationKeyAliases {
            if canonical != "permissionProfile" {
                object.removeValue(forKey: local)
                if let value = object[canonical] { object[local] = value }
            }
        }
        if let storedProfile = object["permissionModeRawValue"] {
            guard let value = storedProfile as? String else {
                throw MacApplicationPortError.invalidResponse
            }
            _ = try ApplePermissionMode.configured(value)
        }
        let sanitized = try JSONSerialization.data(withJSONObject: object)
        return try decoder.decode(StoredMetadata.self, from: sanitized)
    }

    private func readAsync<Value: Sendable>(
        priority: TaskPriority = .userInitiated,
        _ operation: @escaping @Sendable (MacApplicationPort) throws -> Value
    ) async throws -> Value {
        let backgroundStore = store
        return try await MacConversationReadTask.run(priority: priority) { try operation(backgroundStore) }
    }

    private func enqueueOnMetadataQueue<Value: Sendable>(
        _ operation: @escaping @Sendable (MacApplicationPort) throws -> Value,
        completion: @escaping @MainActor @Sendable (Result<Value, Error>) -> Void
    ) {
        let backgroundStore = store
        metadataQueue.async {
            let result = Result { try operation(backgroundStore) }
            Task { @MainActor in completion(result) }
        }
    }

    nonisolated private static func activeConversationRun(store: MacApplicationPort, conversationID: String) throws -> (runID: String, assistantMessageID: String)? {
        guard let run = try store.activeRunIdentity(conversationID: conversationID), run.kind == "conversation",
              let assistant = run.assistantMessageID, !assistant.isEmpty, !run.runID.isEmpty else { return nil }
        return (run.runID, assistant)
    }

    var databaseURL: URL { store.databaseURL }
    func submissionParentMessageID(conversationID: String) throws -> String? {
        try store.loadConversationWindow(conversationID, limit: 1, contentByteLimit: 1).projection.messages.last?.messageID
    }
    var defaultPermissionMode: ApplePermissionMode { MacAssistantPreferences.defaultPermissionMode(in: store) }
    var memoryEnabledDefault: Bool { MacAssistantPreferences.memoryEnabled(in: store) }
    func memoryEnabledDefaultAsync() async -> Bool {
        let store = store; return await Task.detached(priority: .userInitiated) { MacAssistantPreferences.memoryEnabled(in: store) }.value
    }
    func retrievalEnabledDefaultAsync() async -> Bool {
        let store = store; return await Task.detached(priority: .userInitiated) { MacAssistantPreferences.retrievalEnabled(in: store) }.value
    }
    var userPreferences: String { MacAssistantPreferences.userPreferences(in: store) }
    func activeCanonicalRunID(conversationID: String) throws -> String? { try Self.activeConversationRun(store: store, conversationID: conversationID)?.runID }
    func permissionConfigurationSnapshot(conversationID: String, unresolvedRunIDs: [String], sourceUnconfirmed: Bool) throws -> MacApplicationPort.PermissionConfigurationSnapshot {
        try store.permissionConfigurationSnapshot(conversationID: conversationID, unresolvedRunIDs: unresolvedRunIDs, sourceUnconfirmed: sourceUnconfirmed)
    }
    func activeCanonicalRunOwner(conversationID: String) throws -> (runID: String, assistantMessageID: String)? {
        try Self.activeConversationRun(store: store, conversationID: conversationID)
    }
    func activeCanonicalRunOwnerAsync(conversationID: String) async throws -> (runID: String, assistantMessageID: String)? {
        try await readAsync { try Self.activeConversationRun(store: $0, conversationID: conversationID) }
    }
    func permissionConfigurationOwnerFactsAsync(conversationID: String, unresolvedRunIDs: [String], sourceUnconfirmed: Bool = false) async throws -> MacPermissionConfigurationOwnerFacts {
        try await readAsync { store in
            let snapshot = try store.permissionConfigurationSnapshot(conversationID: conversationID, unresolvedRunIDs: Set(unresolvedRunIDs).sorted(), sourceUnconfirmed: sourceUnconfirmed)
            switch snapshot.owner.kind {
            case "inactive": return .inactive
            case "local":
                guard let runID = snapshot.owner.run_id, !runID.isEmpty else { throw MacApplicationPortError.invalidResponse }
                return .local(runID: runID)
            case "remote":
                guard let identity = snapshot.owner.identity, identity.conversation_id == conversationID else { throw MacApplicationPortError.invalidResponse }
                return .remote(identity)
            default: throw MacApplicationPortError.invalidResponse
            }
        }
    }
    func remoteSubmissionIntent(conversationID: String) throws -> MacRemoteSubmissionIntent? { try store.remoteSubmissionIntent(conversationID: conversationID) }
    func canonicalRunTerminal(conversationID: String, runID: String) throws -> MacCanonicalRunTerminal? { try store.canonicalRunTerminal(conversationID: conversationID, runID: runID) }
    func requestRunCancellation(_ request: MacRunCancellationRequest) throws -> MacRunCancellationReceipt { try store.requestRunCancellation(request) }
    func inspectRunRecovery(conversationID: String, expectedRunID: String, assistantMessageID: String) throws -> MacRunRecoveryInspection {
        try store.inspectRunRecovery(conversationID: conversationID, expectedRunID: expectedRunID, assistantMessageID: assistantMessageID)
    }
    func inspectRunRecoveryAsync(conversationID: String, expectedRunID: String, assistantMessageID: String) async throws -> MacRunRecoveryInspection {
        try await readAsync { try $0.inspectRunRecovery(conversationID: conversationID, expectedRunID: expectedRunID, assistantMessageID: assistantMessageID) }
    }
    func makeWindowModel() -> MacConversationWindowModel { MacConversationWindowModel(store: store) }
    func displayProjectionAsync(conversationID: String) async throws -> MacCanonicalConversationProjectionV1 {
        let projection = try await readAsync { try $0.loadConversationWindow(conversationID).projection }
        try Task.checkCancellation(); return projection
    }
    func conversationIDs() throws -> [String] { try store.listConversations().map(\.id) }
    func loadCanonicalConversationAsync(conversationID: String) async throws -> MacCanonicalConversation? {
        try await readAsync(priority: .utility) { try $0.loadConversation(conversationID) }
    }
    @discardableResult func upsertPermissionGrant(_ input: MacCanonicalPermissionGrantInput) throws -> MacCanonicalPermissionGrant { try store.upsertPermissionGrant(input) }

    func loadSidebar(eagerConversationID: String? = nil) throws -> [MacStoredConversation] {
        try loadArchives(eagerConversationID: eagerConversationID, loadsAllTranscripts: false)
    }

    private func loadArchives(eagerConversationID: String?, loadsAllTranscripts: Bool) throws -> [MacStoredConversation] {
        var archives: [MacStoredConversation] = []
        for summary in try store.listConversations(rootsOnly: !loadsAllTranscripts) {
            if !loadsAllTranscripts { sidebarStamps[summary.id] = Self.sidebarStamp(summary) }
            do {
                let configuration = try store.loadConversationMetadata(summary.id)
                if !loadsAllTranscripts, eagerConversationID != summary.id,
                   let settings = configuration?.settingsJSON,
                   let object = try JSONSerialization.jsonObject(with: Data(settings.utf8)) as? [String: Any],
                   object["agentRoomOwner"] != nil { continue }
                let shouldLoadTranscript = loadsAllTranscripts || eagerConversationID == summary.id
                let messages: [MacChatMessage]
                let contextUsage: MacCanonicalConversationProjectionV1.ContextUsage?
                if shouldLoadTranscript {
                    let loaded = try Self.loadJournalTranscript(store: store, conversationID: summary.id)
                    recordProjectionSequence(loaded.snapshot.sequence, conversationID: summary.id)
                    messages = loaded.messages; contextUsage = loaded.snapshot.projection.contextUsage
                } else {
                    messages = []; contextUsage = nil
                }
                archives.append(try buildStoredConversation(
                    id: summary.id, title: summary.title, summary: summary, configuration: configuration,
                    messages: messages, contextUsage: contextUsage))
            } catch {
                Logger.shared.log("Skipped an unreadable canonical conversation", level: .error, category: "MacConversationStore",
                    metadata: ["conversation": String(summary.id.prefix(12)), "error": error.localizedDescription])
            }
        }
        return archives
    }

    /// Core lists at most this many conversations, so a full list says nothing about older ones.
    private static let sidebarLimit = 200

    nonisolated private static func sidebarStamp(_ summary: MacCanonicalConversationSummary) -> String {
        "\(summary.revision)/\(summary.configurationRevision ?? 0)/\(summary.updatedAtMs)/\(summary.title)"
    }

    /// This change could not be taken over yet. Report the row again next time.
    func rereadSidebarRow(_ id: String) { sidebarStamps[id] = nil }

    /// Rows that differ from the last read, and the ids Core still lists. The ids
    /// are nil when the list is full and a missing row may just be an old one.
    func sidebarChanges() async throws -> (changed: [MacConversation], present: Set<String>?) {
        let known = sidebarStamps
        let (summaries, metadata) = try await readAsync(priority: .utility) { store in
            let summaries = try store.listConversations(rootsOnly: true)
            var metadata: [String: MacCanonicalConversationMetadata] = [:]
            for summary in summaries where known[summary.id] != Self.sidebarStamp(summary) {
                try Task.checkCancellation()
                metadata[summary.id] = try? store.loadConversationMetadata(summary.id)
            }
            return (summaries, metadata)
        }
        var changed: [MacConversation] = []
        for summary in summaries where known[summary.id] != Self.sidebarStamp(summary) {
            sidebarStamps[summary.id] = Self.sidebarStamp(summary)
            let configuration = metadata[summary.id]
            // Expert contexts belong to their room and never get a row of their own.
            if let settings = configuration?.settingsJSON,
               let object = try? JSONSerialization.jsonObject(with: Data(settings.utf8)) as? [String: Any],
               object["agentRoomOwner"] != nil { continue }
            if let row = try? buildStoredConversation(id: summary.id, title: summary.title, summary: summary,
                                                      configuration: configuration, messages: [], contextUsage: nil) {
                changed.append(row.conversation)
            }
        }
        return (changed, summaries.count < Self.sidebarLimit ? Set(summaries.map(\.id)) : nil)
    }

    private func buildStoredConversation(
        id: String, title: String, summary: MacCanonicalConversationSummary,
        configuration: MacCanonicalConversationMetadata?, messages: [MacChatMessage],
        estimatedUsedTokens: Int? = nil, contextUsage: MacCanonicalConversationProjectionV1.ContextUsage?
    ) throws -> MacStoredConversation {
        let metadata = try configuration?.settingsJSON.map { try decodeStoredMetadata(Data($0.utf8)) }
        let canonical = MacConversation(id: id, title: title, preview: "", updatedAt: Self.date(milliseconds: summary.updatedAtMs), isPinned: false, isPersisted: true)
        var conversation = metadata?.applying(to: canonical) ?? canonical
        conversation.configurationRevision = configuration?.configurationRevision
        conversation.title = title; conversation.updatedAt = Self.date(milliseconds: summary.updatedAtMs); conversation.isPersisted = true
        if let ws = summary.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines), !ws.isEmpty { conversation.workspaceRoot = ws }
        conversation.createdAt = Self.date(milliseconds: summary.createdAtMs)
        conversation.lastUserMessageAt = summary.lastUserMessageAtMs.map { Self.date(milliseconds: $0) }
        if summary.isPinned != nil { conversation.shelf = summary.shelf }
        if let latestUserText = messages.last(where: { $0.role == .user })?.text { conversation.preview = String(latestUserText.prefix(120)) }
        return MacStoredConversation(conversation: conversation, messages: messages, knowledge: metadata?.knowledge,
            estimatedUsedTokens: estimatedUsedTokens, contextUsage: contextUsage)
    }

    func load(conversationID: String, windowed: Bool = false) throws -> MacStoredConversation? {
        guard let summary = try store.listConversations().first(where: { $0.id == conversationID }) else { return nil }
        let loaded = try Self.loadJournalTranscript(store: store, conversationID: conversationID, windowed: windowed)
        recordProjectionSequence(loaded.snapshot.sequence, conversationID: conversationID)
        let configuration = try store.loadConversationMetadata(conversationID)
        return try buildStoredConversation(id: loaded.snapshot.projection.conversationID, title: loaded.snapshot.projection.title,
            summary: summary, configuration: configuration, messages: loaded.messages, contextUsage: loaded.snapshot.projection.contextUsage)
    }

    func loadAsync(conversationID: String, windowed: Bool = false) async throws -> MacStoredConversation? {
        while true {
            try Task.checkCancellation()
            let (snapshot, messages, estimatedUsedTokens, summary, metadataJSON) = try await readAsync { backgroundStore in
                let loaded = try Self.loadJournalTranscript(store: backgroundStore, conversationID: conversationID, windowed: windowed)
                try Task.checkCancellation()
                let messages = loaded.messages
                let transcriptBytes = messages.reduce(into: 0) { $0 += $1.text.utf8.count }
                let estimate = transcriptBytes > 1_000_000
                    ? max(1, transcriptBytes / 4)
                    : MacContextTokenEstimator.estimate(messages: messages, draft: "", promptTemplate: "", userPreferences: "")
                try Task.checkCancellation()
                let summary = try backgroundStore.listConversations().first { $0.id == conversationID }
                try Task.checkCancellation()
                return (loaded.snapshot, messages, estimate, summary, try backgroundStore.loadConversationMetadata(conversationID))
            }
            try Task.checkCancellation()
            if let current = projectionSequences[conversationID], current > snapshot.sequence { continue }
            recordProjectionSequence(snapshot.sequence, conversationID: conversationID)
            guard let summary else { return nil }
            return try buildStoredConversation(id: snapshot.projection.conversationID, title: snapshot.projection.title,
                summary: summary, configuration: metadataJSON, messages: messages,
                estimatedUsedTokens: estimatedUsedTokens, contextUsage: snapshot.projection.contextUsage)
        }
    }

    func prepareRemoteSubmission(
        conversation: MacConversation,
        userMessage: MacChatMessage,
        assistantMessage: MacChatMessage,
        runID: String,
        sourceHostID: String,
        clientID: String,
        queuedUserCommandID: String? = nil,
        queuedMessageID: String? = nil
    ) throws {
        let canonicalUserMessageID = queuedUserCommandID.map { "ui:\($0):user" } ?? userMessage.id.uuidString
        if let command = queuedUserCommandID {
            guard command == runID, MacCanonicalMessageIdentity.stableID(canonicalUserMessageID) == userMessage.id else {
                throw MacApplicationServiceError.invalidResponse
            }
        }
        let userPartID = "\(canonicalUserMessageID):body"
        let canonicalAssistantMessageID = "\(runID):assistant"
        let expectedVisibleID = MacCanonicalMessageIdentity.stableID(
            canonicalAssistantMessageID
        )
        guard assistantMessage.id == expectedVisibleID else {
            throw MacLocalAgentContractError.visibleAssistantIdentityMismatch(
                canonicalID: canonicalAssistantMessageID,
                expected: expectedVisibleID?.uuidString ?? "",
                actual: assistantMessage.id.uuidString
            )
        }
        let assistantPartID = "\(canonicalAssistantMessageID):text"
        let plainUserText = userMessage.attachmentNames.isEmpty
            && userMessage.attachmentURLs.isEmpty
            && userMessage.presentation == nil
        _ = try store.prepareRemoteSubmission(
            MacPrepareRemoteSubmissionInput(
                conversationID: conversation.id,
                conversationTitle: conversation.title,
                submissionID: runID,
                sourceHostID: sourceHostID,
                clientID: clientID,
                userMessageID: canonicalUserMessageID,
                userPartID: userPartID,
                userText: userMessage.text,
                userContentJSON: plainUserText ? nil : try encodedMessage(userMessage),
                assistantMessageID: canonicalAssistantMessageID,
                assistantPartID: assistantPartID,
                contextCheckpointID: nil,
                createdAtMs: Self.milliseconds(userMessage.createdAt),
                queuedMessageID: queuedMessageID
            )
        )
    }

    func rename(conversationID: String, title: String) throws {
        _ = try store.renameConversation(
            conversationID,
            title: title,
            updatedAtMs: Self.milliseconds(.now)
        )
    }

    func adoptMessageTitle(conversationID: String, title: String, editedMessageID: String? = nil) throws -> Bool {
        struct Settings: Decodable { let titleSource: MacConversationTitleSource? }
        guard !title.isEmpty, let metadata = try store.loadConversationMetadata(conversationID) else { return false }
        let settings = try JSONDecoder().decode(Settings.self, from: Data((metadata.settingsJSON ?? "{}").utf8))
        guard settings.titleSource != .user else { return false }
        if let editedMessageID {
            guard settings.titleSource == .firstMessage || settings.titleSource == .automatic else { return false }
            let page = try store.loadConversationProjectionPageV1(conversationID, offset: 0, limit: 1)
            guard page.messages.first?.messageID == editedMessageID, page.messages.first?.role == .user else { return false }
            if page.title == title { return true }
        }
        return try store.renameConversation(conversationID, title: title, source: .firstMessage,
            expectedRevision: UInt64(metadata.revision), updatedAtMs: Self.milliseconds(.now))
    }

    /// A nil knowledge argument means this operation does not own a knowledge
    /// edit. Use an explicit `.empty` document to clear knowledge.
    func saveMetadata(
        conversation: MacConversation,
        knowledge: MacConversationKnowledge?
    ) throws {
        let data = try encoder.encode(StoredMetadata(conversation: conversation, knowledge: knowledge))
        try metadataQueue.sync {
            _ = try Self.writeMetadata(data, conversationID: conversation.id,
                expectedRevision: conversation.configurationRevision, store: store)
        }
    }

    /// Capture values on the main actor, enqueue immediately, then return
    /// without waiting for service I/O. Submission order is also shared with
    /// synchronous imports and deletion; callbacks never mutate another save.
    func enqueueMetadataSave(
        conversation: MacConversation, knowledge: MacConversationKnowledge?,
        configurationCommitted: @escaping @MainActor @Sendable (Int64) -> Void = { _ in },
        completion: @escaping @MainActor @Sendable (Result<Void, Error>) -> Void
    ) throws {
        let data = try encoder.encode(StoredMetadata(conversation: conversation, knowledge: knowledge))
        let conversationID = conversation.id, expectedRevision = conversation.configurationRevision
        enqueueOnMetadataQueue({
            try Self.writeMetadata(data, conversationID: conversationID, expectedRevision: expectedRevision, store: $0)
        }, completion: { result in
            if case .success(let receipt) = result, receipt.previous == expectedRevision { configurationCommitted(receipt.current) }
            completion(result.map { _ in () })
        })
    }

    nonisolated private static let configurationKeyAliases = [
        "selectedPromptTemplateID": "promptTemplateID", "promptResponseStyle": "responseStyleRawValue",
        "executionBackend": "executionBackendRawValue", "permissionProfile": "permissionModeRawValue",
        "externalExecutionSessions": "externalExecutionSessionIDs"
    ]

    nonisolated private static func writeMetadata(_ data: Data, conversationID: String, expectedRevision: Int64?,
                                                  store: MacApplicationPort) throws -> (previous: Int64, current: Int64) {
        guard let owned = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw MacApplicationPortError.rejected("Invalid Mac conversation metadata.")
        }
        var fields = owned
        if let knowledge = fields["knowledge"] as? [String: Any] {
            fields["knowledge"] = knowledge.filter { ["keyPointsMarkdown", "wikiMarkdown"].contains($0.key) }
        }
        fields.removeValue(forKey: "modelSelectionID")
        fields.removeValue(forKey: "modelOverrides")
        fields.removeValue(forKey: "executionHostRawValue")
        // Permission edits have their own sparse CAS command. Archiving stale
        // composer metadata must never submit an unconfirmed permission draft.
        fields.removeValue(forKey: "permissionModeRawValue")
        fields.removeValue(forKey: "version")
        // So does the place in the list. An old copy here must not undo a pin
        // set on another device.
        fields.removeValue(forKey: "isPinned")
        // Browser snapshots are a device presentation, never configuration.
        fields.removeValue(forKey: "browserSnapshot")
        // Knowledge is shared with other clients. A metadata-only save must
        // not replace it with a cached document or interpret omission as clear.
        // Other absent optional Mac fields retain their explicit reset meaning.
        for key in StoredMetadata.CodingKeys.allCases {
            if key == .modelSelectionID || key == .modelOverrides || key == .executionHostRawValue || key == .permissionModeRawValue { continue }
            if key == .version || key == .browserSnapshot || key == .isPinned { continue }
            if key == .knowledge && owned[key.rawValue] == nil { continue }
            if owned[key.rawValue] == nil { fields[key.rawValue] = NSNull() }
        }
        guard let expectedRevision, let conversation = try store.loadConversationMetadata(conversationID),
              let currentRevision = conversation.configurationRevision else {
            throw MacApplicationPortError.rejected("Conversation is unavailable for metadata editing.")
        }
        for (canonical, local) in configurationKeyAliases {
            if let value = fields.removeValue(forKey: local) { fields[canonical] = value }
        }
        // Omission inherits the backend. Only an explicit selection should pin Nola.
        if fields["executionBackend"] is NSNull { fields.removeValue(forKey: "executionBackend") }
        let stored = try conversation.settingsJSON.flatMap { $0.data(using: .utf8) }
            .map { try JSONSerialization.jsonObject(with: $0) as? [String: Any] ?? [:] } ?? [:]
        fields = fields.filter { key, value in
            !NSDictionary(dictionary: ["v": value]).isEqual(to: ["v": stored[key] ?? NSNull()])
        }
        // A second window can have already committed the same values. A no-op
        // acknowledges its newer revision without overwriting a concurrent edit.
        guard !fields.isEmpty else { return (expectedRevision, currentRevision) }
        guard currentRevision == expectedRevision else {
            throw MacApplicationPortError.rejected("Conversation is unavailable for metadata editing.")
        }
        let patch = String(decoding: try JSONSerialization.data(withJSONObject: fields, options: [.sortedKeys]), as: UTF8.self)
        let result = try store.patchConversationConfiguration(
            MacCanonicalPatchConversationMetadataInput(
                conversationID: conversationID,
                expectedRevision: expectedRevision,
                patchJSON: patch,
                updatedAtMs: Self.milliseconds(.now)
            )
        )
        let snapshot = try result.committedSnapshot()
        guard let revisionValue = snapshot["configurationRevision"],
              let revision = try JSONSerialization.jsonObject(with: JSONEncoder().encode(["v": revisionValue])) as? [String: NSNumber],
              let current = revision["v"]?.int64Value else { throw MacApplicationPortError.invalidResponse }
        return (expectedRevision, current)
    }

    /// Pin or archive a conversation. Resolves to its shelf and revision in Core.
    func enqueueShelfChange(
        conversationID: String, _ change: AppleConversationShelf.Change,
        completion: @escaping @MainActor @Sendable (Result<(shelf: AppleConversationShelf, previous: Int64, revision: Int64), Error>) -> Void
    ) {
        enqueueOnMetadataQueue({ store in
            guard let revision = try store.loadConversationMetadata(conversationID)?.configurationRevision else {
                throw MacApplicationPortError.invalidResponse
            }
            let snapshot = try store.patchConversationConfiguration(.init(
                conversationID: conversationID, expectedRevision: revision,
                patchJSON: String(decoding: JSONEncoder().encode(change.patch), as: UTF8.self), updatedAtMs: Self.milliseconds(.now)
            )).committedSnapshot()
            guard change.patch.allSatisfy({ snapshot[$0.key] == .bool($0.value) }),
                  case .bool(let pinned)? = snapshot["isPinned"], case .bool(let archived)? = snapshot["isArchived"],
                  let idle = snapshot["idleSinceMs"]?.journalInt64,
                  let committed = snapshot["configurationRevision"]?.journalInt64 else {
                throw MacApplicationPortError.invalidResponse
            }
            return (AppleConversationShelf(isPinned: pinned, isArchived: archived, idleSinceMs: idle), revision, committed)
        }, completion: completion)
    }

    /// Use the same queue as metadata saves, imports and deletion. Read the
    /// revision here, after earlier writes, rather than when the picker opens.
    func enqueueWorkspaceConfiguration(
        conversationID: String, root: String,
        completion: @escaping @MainActor @Sendable (Result<Int64, Error>) -> Void
    ) {
        enqueueOnMetadataQueue({ store in
            guard let revision = try store.loadConversationMetadata(conversationID)?.configurationRevision else {
                throw MacApplicationPortError.invalidResponse
            }
            let patch = try JSONEncoder().encode(["workspace_root": root])
            let snapshot = try store.patchConversationConfiguration(.init(
                conversationID: conversationID, expectedRevision: revision,
                patchJSON: String(decoding: patch, as: UTF8.self), updatedAtMs: Self.milliseconds(.now)
            )).committedSnapshot()
            guard snapshot["conversationId"] == .string(conversationID),
                  snapshot["workspace_root"] == .string(root),
                  let committed = snapshot["configurationRevision"]?.journalInt64, committed > revision else {
                throw MacApplicationPortError.invalidResponse
            }
            return committed
        }, completion: completion)
    }

    nonisolated struct PermissionConfigurationReceipt: Sendable {
        let mode: ApplePermissionMode
        let revision: Int64
    }

    func enqueuePermissionConfiguration(conversationID: String, expectedRevision: Int64, expectedRunID: String?, expectedSourceHostID: String?, mode: ApplePermissionMode,
        completion: @escaping @MainActor @Sendable (Result<PermissionConfigurationReceipt, Error>) -> Void) {
        enqueueOnMetadataQueue({ backgroundStore in
            let committed = try backgroundStore.setConversationPermission(.init(conversationID: conversationID,
                expectedRevision: expectedRevision, expectedRunID: expectedRunID,
                expectedSourceHostID: expectedSourceHostID, profile: mode.rawValue,
                updatedAtMs: Self.milliseconds(.now))).committedSnapshot()
            guard expectedRevision < Int64.max,
                  committed["conversationId"] == .string(conversationID),
                  committed["permissionProfile"] == .string(mode.rawValue),
                  let value = committed["configurationRevision"],
                  let decoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(["revision": value])) as? [String: NSNumber],
                  let revision = decoded["revision"]?.int64Value, revision == expectedRevision + 1 else {
                throw MacApplicationPortError.invalidResponse
            }
            return PermissionConfigurationReceipt(mode: mode, revision: revision)
        }, completion: completion)
    }

    func reloadPermissionConfiguration(conversationID: String,
        completion: @escaping @MainActor @Sendable (Result<PermissionConfigurationReceipt, Error>) -> Void) {
        enqueueOnMetadataQueue({ backgroundStore in
            guard let stored = try backgroundStore.loadConversationMetadata(conversationID) else {
                throw MacApplicationPortError.rejected("Conversation is unavailable for permission editing.")
            }
            let control = try backgroundStore.conversationRuntimeSnapshot(conversationID: conversationID).control
            return PermissionConfigurationReceipt(mode: try ApplePermissionMode.configured(control.permissionProfile),
                revision: try Self.requireConfigurationRevision(stored))
        }, completion: completion)
    }

    nonisolated struct ModelConfigurationReceipt: Sendable {
        nonisolated struct Settings: Decodable, Sendable {
            let modelSelectionID: String?
            let modelOverrides: [String: MacConversationModelOverride]?
            let executionHostRawValue: String?
            let executionBackend: String?
        }
        let settings: Settings
        let revision: Int64

        init(settingsJSON: String?, revision: Int64) throws {
            settings = try JSONDecoder().decode(Settings.self, from: Data((settingsJSON ?? "{}").utf8))
            self.revision = revision
        }
    }

    nonisolated enum ModelConfigurationConflict: Error, LocalizedError {
        case staleSnapshot
        var errorDescription: String? { "Conversation configuration changed. Reload before editing." }
    }

    func reloadModelConfiguration(conversationID: String,
        completion: @escaping @MainActor @Sendable (Result<ModelConfigurationReceipt, Error>) -> Void) {
        enqueueOnMetadataQueue({ backgroundStore in
            guard let stored = try backgroundStore.loadConversationMetadata(conversationID) else {
                throw MacApplicationPortError.rejected("Conversation configuration is unavailable.")
            }
            return try ModelConfigurationReceipt(settingsJSON: stored.settingsJSON, revision: Self.requireConfigurationRevision(stored))
        }, completion: completion)
    }

    func enqueueModelConfiguration(
        conversation: MacConversation, selectionID: String?, host: MacExecutionHost? = nil, changesSelection: Bool = true,
        resetBackend: Bool = false,
        overrideEdit: (key: String, baseline: MacConversationModelOverride, value: MacConversationModelOverride)? = nil,
        completion: @escaping @MainActor @Sendable (Result<ModelConfigurationReceipt, Error>) -> Void
    ) {
        enqueueOnMetadataQueue({ backgroundStore in
            guard let expectedRevision = conversation.configurationRevision else { throw ModelConfigurationConflict.staleSnapshot }
            guard let stored = try backgroundStore.loadConversationMetadata(conversation.id) else {
                throw MacApplicationPortError.rejected("Conversation configuration is unavailable.")
            }
            let current = try ModelConfigurationReceipt(settingsJSON: stored.settingsJSON, revision: Self.requireConfigurationRevision(stored))
            guard current.revision == expectedRevision,
                  (current.settings.executionBackend ?? "nola") == (conversation.executionBackendRawValue ?? "nola"),
                  current.settings.modelSelectionID == conversation.modelSelectionID else { throw ModelConfigurationConflict.staleSnapshot }
            let result: MacConfigurationCommitResult
            if let edit = overrideEdit {
                guard (current.settings.modelOverrides?[edit.key] ?? .init()) == edit.baseline else {
                    throw ModelConfigurationConflict.staleSnapshot
                }
                guard let before = try JSONSerialization.jsonObject(with: JSONEncoder().encode(edit.baseline)) as? [String: Any],
                      let after = try JSONSerialization.jsonObject(with: JSONEncoder().encode(edit.value)) as? [String: Any] else {
                    throw MacApplicationPortError.rejected("Invalid model parameter edit.")
                }
                var changes: [String: Any] = [:]
                for key in Set(before.keys).union(after.keys) where !NSDictionary(dictionary: ["v": before[key] ?? NSNull()]).isEqual(to: ["v": after[key] ?? NSNull()]) {
                    changes[key] = after[key] ?? NSNull()
                }
                let json = String(decoding: try JSONSerialization.data(withJSONObject: ["modelOverrides": [edit.key: changes]]), as: UTF8.self)
                result = try backgroundStore.patchConversationConfiguration(.init(conversationID: conversation.id,
                    expectedRevision: expectedRevision, patchJSON: json, updatedAtMs: Self.milliseconds(.now)))
            } else {
                let selection: SelectConversationExecutionCommand<MacCanonicalJSONValue>.Selection
                if changesSelection { selection = selectionID.map { .model(id: $0) } ?? .inherit }
                else if let host { selection = .location(executionHost: host.rawValue) }
                else { throw MacApplicationPortError.rejected("Missing execution selection") }
                result = try backgroundStore.selectConversationExecution(.init(input: .init(
                    conversation_id: conversation.id, expected_revision: expectedRevision, selection: selection,
                    updated_at_ms: Self.milliseconds(.now), execution_host: changesSelection ? host?.rawValue : nil,
                    patch: resetBackend ? ["executionBackend": .string("nola")] : nil)))
            }
            if result.status == .conflict { throw ModelConfigurationConflict.staleSnapshot }
            let receipt = try result.committedSnapshot()
            // Use the same sparse settings as reload. The header also contains display defaults.
            guard receipt["conversationId"] == .string(conversation.id),
                  let revision = receipt["configurationRevision"]?.journalInt64, revision > expectedRevision,
                  let settings = receipt["settings_json"]?.journalString else {
                throw MacApplicationPortError.invalidResponse
            }
            let committed = try ModelConfigurationReceipt(settingsJSON: settings, revision: revision)
            if resetBackend, (committed.settings.executionBackend ?? "nola") != "nola" {
                throw ModelConfigurationConflict.staleSnapshot
            }
            return committed
        }, completion: completion)
    }

    nonisolated private static func requireConfigurationRevision(_ metadata: MacCanonicalConversationMetadata) throws -> Int64 {
        guard let revision = metadata.configurationRevision, revision > 0 else { throw MacApplicationPortError.invalidResponse }
        return revision
    }

    nonisolated func delete(conversationID: String) throws {
        try metadataQueue.sync {
            _ = try store.deleteConversation(conversationID)
        }
    }

    nonisolated func deleteAsync(conversationID: String) async throws {
        let port = store
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            metadataQueue.async {
                do {
                    _ = try port.deleteConversation(conversationID)
                    continuation.resume(returning: ())
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    func restoreBackupSnapshot(_ conversations: [MacStoredConversation]) throws {
        let writer = try MacArchiveRestoreWriter(port: store)
        for conversation in conversations {
            try writer.appendProfile(creationInput(for: conversation))
            for (ordinal, message) in conversation.messages.enumerated() {
                guard message.deferredContent == nil else {
                    throw MacApplicationPortError.rejected("Restore requires original message content, not a deferred preview.")
                }
                let plainText = message.attachmentNames.isEmpty && message.attachmentURLs.isEmpty && message.presentation == nil
                try writer.appendMessage(
                    messageInput(message, ordinal: ordinal, includePresentationJSON: !plainText),
                    conversationID: conversation.conversation.id
                )
            }
        }
        try writer.commit()
    }

    func restoreCanonicalBackupSnapshot(_ conversations: [MacBackupConversation]) throws { try MacArchiveRestoreWriter.restore(conversations, port: store) }
    func restoreCanonicalBackupSnapshotAsync(_ conversations: [MacBackupConversation]) async throws {
        try await readAsync(priority: .utility) { try MacArchiveRestoreWriter.restore(conversations, port: $0) }
    }
    private func emptyConversation(localModel: MacLocalModelProfile?, templateID: UUID?) -> MacConversation {
        let option = localModel.map { MacChatModelOption(source: .local, modelID: $0.id, displayName: $0.displayName) }
        return MacConversation(title: String(localized: "New Conversation"), preview: "", updatedAt: .now,
            isPinned: false, promptTemplateID: templateID, promptTemplateSelectionIsExplicit: true,
            modelSelectionID: option?.id, executionHostRawValue: option == nil ? nil : MacExecutionHost.local.rawValue,
            executionBackendRawValue: option == nil ? nil : "nola")
    }

    nonisolated private static func createNew(
        _ input: MacCanonicalCreateConversationInput, using store: MacApplicationPort
    ) throws -> Int64 {
        // Fresh IDs need only the atomic Core create. No existence probe,
        // transcript import, or retry under a second ID on failure.
        let result = try store.createConversation(input)
        guard result.created, let revision = result.initialConfigurationRevision else {
            throw MacApplicationPortError.invalidResponse
        }
        return revision
    }

    func createEmptyConversation(localModel: MacLocalModelProfile? = nil) throws -> MacConversation {
        var conversation = try emptyConversation(localModel: localModel, templateID: MacPromptLibrary.defaultTemplateID(using: store))
        let input = try creationInput(for: MacStoredConversation(conversation: conversation, messages: []))
        conversation.configurationRevision = try Self.createNew(input, using: store)
        conversation.isPersisted = true
        return conversation
    }

    func createEmptyConversationAsync(localModel: MacLocalModelProfile? = nil) async throws -> MacConversation {
        let template = try await MacPromptLibrary.defaultTemplateIDAsync(using: store)
        var conversation = emptyConversation(localModel: localModel, templateID: template)
        let input = try creationInput(for: MacStoredConversation(conversation: conversation, messages: []))
        let port = store
        // Once submitted, always observe the result even if navigation changes.
        conversation.configurationRevision = try await Task.detached(priority: .userInitiated) {
            try Self.createNew(input, using: port)
        }.value
        conversation.isPersisted = true
        return conversation
    }

    @discardableResult func ensureConversation(_ conversation: MacConversation) throws -> Int64? {
        guard try store.loadConversation(conversation.id) == nil else { return conversation.configurationRevision }
        return try createSnapshot(MacStoredConversation(conversation: conversation, messages: []))
    }
    func clear() throws { for conversation in try store.listConversations() { _ = try store.deleteConversation(conversation.id) } }
    func contextCheckpointCountAsync(conversationID: String) async throws -> Int {
        try await readAsync(priority: .utility) { try $0.countContextCheckpoints(conversationID) }
    }
    @discardableResult func commitContextCheckpoint(_ input: MacCanonicalContextCommit) throws -> MacCanonicalContextAggregate { try store.commitContextCheckpoint(input) }
    nonisolated func conversationSourceOwner(conversationID: String) throws -> AppleConversationSourceOwner { try store.conversationSourceOwner(conversationID: conversationID) }
    func cachedRemotePeers(_ contextIDs: Set<String>, parentID: String) async -> Set<String> {
        guard !contextIDs.isEmpty else { return [] }
        let store = store
        return await Task.detached {
            guard let parent = try? store.conversationSourceOwner(conversationID: parentID), case .remote = parent else { return [] }
            return contextIDs.filter { (try? store.conversationSourceOwner(conversationID: $0)) == parent }
        }.value
    }
    func sessionProjection(conversationID: String) throws -> MacCanonicalSessionProjection? { try store.loadSessionProjection(conversationID) }
    func sessionProjectionAsync(conversationID: String) async throws -> MacCanonicalSessionProjection? { try await readAsync { try $0.loadSessionProjection(conversationID) } }
    func conversationPlanAsync(conversationID: String) async throws -> MacCanonicalConversationPlan? { try await readAsync { try $0.conversationPlan(conversationID) } }

    func controlIdleGoal(owner: String, control: AppleGoalControl) async throws {
        let port = store
        try await Task.detached(priority: .userInitiated) {
            try port.controlIdleGoal(conversationID: owner, control: control)
        }.value
    }

    func inspectorEntry(conversationID owner: String, remote: MacRemoteConversationProgress?) async throws -> MacInspectorDisplayEntry {
        try await readAsync(priority: .utility) { port in
            try Task.checkCancellation()
            let projection = try remote ?? port.inspectorProgress(owner)
            guard projection.conversation_id == owner else { throw MacApplicationPortError.invalidResponse }
            return MacInspectorDisplayEntry(owner: owner, projection: projection)
        }
    }

    func permissionProjection(conversationID: String) throws -> MacCorePermissionProjection? { try Self.permissionProjection(store: store, conversationID: conversationID) }
    func permissionProjectionAsync(conversationID: String) async throws -> MacCorePermissionProjection? { try await readAsync { try Self.permissionProjection(store: $0, conversationID: conversationID) } }

    nonisolated private static func permissionProjection(store: MacApplicationPort, conversationID: String) throws -> MacCorePermissionProjection? {
        guard let runID = try activeConversationRun(store: store, conversationID: conversationID)?.runID else { return nil }
        try Task.checkCancellation()
        let projection = try store.loadPermissionProjection(conversationID, runID: runID)
        try Task.checkCancellation()
        guard try activeConversationRun(store: store, conversationID: conversationID)?.runID == runID else {
            throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "Permission Run changed during cold read"))
        }
        return projection
    }

    func conversationProjection(conversationID: String) throws -> MacCanonicalConversationProjectionV1 { try loadProjection(conversationID: conversationID) }
    func conversationContextUsage(conversationID: String) throws -> MacCanonicalConversationProjectionV1.ContextUsage { try store.loadConversationContextUsage(conversationID) }
    func conversationContextUsageAsync(conversationID: String) async throws -> MacCanonicalConversationProjectionV1.ContextUsage {
        try await readAsync { try $0.loadConversationContextUsage(conversationID) }
    }
    private func loadProjection(conversationID: String) throws -> MacCanonicalConversationProjectionV1 {
        let snapshot = try store.loadConversationProjectionSnapshot(conversationID)
        recordProjectionSequence(snapshot.sequence, conversationID: conversationID)
        return snapshot.projection
    }
    private func recordProjectionSequence(_ sequence: UInt64, conversationID: String) {
        projectionSequences[conversationID] = max(projectionSequences[conversationID] ?? 0, sequence)
        projectionSequenceOrder.removeAll { $0 == conversationID }; projectionSequenceOrder.append(conversationID)
        while projectionSequenceOrder.count > maximumTrackedProjectionSequences {
            projectionSequences[projectionSequenceOrder.removeFirst()] = nil
        }
    }

    /// Archive reads page canonical rows and retain lazy journal references.
    /// Never silently truncate an export to the selected UI window or hydrate
    /// cumulative answer bodies merely to construct message identities.
    nonisolated private static func loadJournalTranscript(
        store: MacApplicationPort, conversationID: String, windowed: Bool = false
    ) throws -> (snapshot: MacCanonicalConversationSnapshot, messages: [MacChatMessage]) {
        try Task.checkCancellation()
        let newest = try store.loadConversationWindow(conversationID)
        try Task.checkCancellation()
        var page = newest
        var messages = try projectMessages(page, databaseURL: store.databaseURL)
        var visited = Set<Int64>()
        while !windowed && page.hasMore {
            try Task.checkCancellation()
            guard let before = page.beforeOrdinal, visited.insert(before).inserted else {
                throw MacApplicationServiceError.invalidResponse
            }
            page = try store.loadConversationWindow(conversationID, beforeOrdinal: before)
            try Task.checkCancellation()
            guard page.eventSequence == newest.eventSequence,
                  page.projection.revision == newest.projection.revision else {
                throw MacCompactionSourceNavigator.LoadError.snapshotChanged
            }
            messages = try projectMessages(page, databaseURL: store.databaseURL) + messages
        }
        return (.init(projection: newest.projection, sequence: newest.eventSequence), messages)
    }

    func searchConversationAsync(
        conversationID: String,
        query: String,
        limit: Int = 12
    ) async throws -> [MacConversationRecallResult] {
        let backgroundStore = store
        return try await MacConversationReadTask.run {
            try Task.checkCancellation()
            let matches = try backgroundStore.searchConversationText(
                conversationID,
                query: query.trimmingCharacters(in: .whitespacesAndNewlines),
                limit: min(20, max(1, limit))
            )
            try Task.checkCancellation()
            return matches.map { match in
                MacConversationRecallResult(
                    id: match.partID,
                    source: .originalMessage,
                    role: MacChatMessage.Role(rawValue: match.role),
                    content: match.snippet,
                    snippet: match.snippet,
                    messageID: match.messageID,
                    partID: match.partID,
                    messageOrdinal: match.messageOrdinal,
                    startCharacter: match.startCharacter
                )
            }
        }
    }

    private func createSnapshot(_ storedConversation: MacStoredConversation) throws -> Int64? {
        let messages = try messageInputs(for: storedConversation)
        let batches = try importBatches(messages)
        let result = try store.createConversation(creationInput(for: storedConversation))
        guard result.created else { return nil }
        guard !messages.isEmpty else { return result.initialConfigurationRevision }
        var expectedMessageCount = 0
        for (batchIndex, batch) in batches.enumerated() {
            let importResult: MacCanonicalTranscriptImportResult
            do {
                importResult = try store.importConversationTranscript(
                    MacCanonicalImportConversationTranscriptInput(
                        importID: "backup-restore:\(storedConversation.conversation.id):\(batchIndex)",
                        source: "backup_restore",
                        conversationID: storedConversation.conversation.id,
                        expectedMessageCount: expectedMessageCount,
                        messages: batch,
                        importedAtMs: Self.milliseconds(storedConversation.conversation.updatedAt)
                    )
                )
            } catch {
                throw MacApplicationPortError.rejected(
                    "Transcript import batch \(batchIndex) at message \(expectedMessageCount) failed: \(error.localizedDescription)"
                )
            }
            expectedMessageCount = importResult.messageCount
        }
        return result.initialConfigurationRevision
    }

    private func importBatches(
        _ messages: [MacCanonicalMessageInput]
    ) throws -> [[MacCanonicalMessageInput]] {
        let maximumBatchBytes = 12 * 1_024 * 1_024
        var batches: [[MacCanonicalMessageInput]] = []
        var batch: [MacCanonicalMessageInput] = []
        var batchBytes = 1_024
        for message in messages {
            let messageBytes = try encoder.encode(message).count
            guard messageBytes + 1_024 < maximumBatchBytes else {
                throw MacApplicationPortError.rejected(
                    "Backup message \(message.id) exceeds the Application Service import frame limit."
                )
            }
            if !batch.isEmpty, batchBytes + messageBytes >= maximumBatchBytes {
                batches.append(batch)
                batch = []
                batchBytes = 1_024
            }
            batch.append(message)
            batchBytes += messageBytes
        }
        if !batch.isEmpty {
            batches.append(batch)
        }
        return batches
    }

    private func creationInput(for storedConversation: MacStoredConversation) throws -> MacCanonicalCreateConversationInput {
        let localSettings = try String(
            decoding: encoder.encode(
                StoredMetadata(
                    conversation: storedConversation.conversation,
                    knowledge: storedConversation.knowledge
                )
            ),
            as: UTF8.self
        )
        guard var settingsObject = try JSONSerialization.jsonObject(with: Data(localSettings.utf8)) as? [String: Any] else {
            throw MacApplicationPortError.invalidResponse
        }
        for (canonical, local) in Self.configurationKeyAliases where canonical != "permissionProfile" {
            if let value = settingsObject.removeValue(forKey: local) { settingsObject[canonical] = value }
        }
        settingsObject.removeValue(forKey: "browserSnapshot")
        let settings = String(decoding: try JSONSerialization.data(withJSONObject: settingsObject, options: [.sortedKeys]), as: UTF8.self)
        let createdAtMs = storedConversation.messages.first
            .map { Self.milliseconds($0.createdAt) }
            ?? Self.milliseconds(storedConversation.conversation.updatedAt)
        let updatedAtMs = max(
            Self.milliseconds(storedConversation.conversation.updatedAt),
            storedConversation.messages.last.map { Self.milliseconds($0.createdAt) } ?? createdAtMs
        )
        return MacCanonicalCreateConversationInput(
            id: storedConversation.conversation.id,
            title: storedConversation.conversation.title,
            settingsJSON: settings,
            createdAtMs: createdAtMs,
            updatedAtMs: updatedAtMs,
            workspaceRoot: storedConversation.conversation.workspaceRoot
        )
    }

    private func messageInputs(for storedConversation: MacStoredConversation) throws -> [MacCanonicalMessageInput] {
        try storedConversation.messages.enumerated().map { ordinal, message in
            let plainText = message.attachmentNames.isEmpty
                && message.attachmentURLs.isEmpty
                && message.presentation == nil
            return try messageInput(
                message,
                ordinal: ordinal,
                includePresentationJSON: !plainText
            )
        }
    }

    private func messageInput(
        _ message: MacChatMessage, ordinal: Int, includePresentationJSON: Bool
    ) throws -> MacCanonicalMessageInput {
        let timestamp = Self.milliseconds(message.createdAt)
        return MacCanonicalMessageInput(
            id: message.id.uuidString, runID: nil, role: message.role.rawValue,
            status: "completed", ordinal: Int64(ordinal + 1),
            createdAtMs: timestamp, completedAtMs: timestamp,
            parts: [MacCanonicalMessagePartInput(
                id: "\(message.id.uuidString):text", kind: "text", ordinal: 1, state: "completed",
                contentText: message.text,
                contentJSON: includePresentationJSON ? try encodedMessage(message) : nil,
                contentDigest: nil, createdAtMs: timestamp, updatedAtMs: timestamp
            )]
        )
    }

    private func encodedMessage(_ message: MacChatMessage) throws -> String {
        String(decoding: try encoder.encode(message), as: UTF8.self)
    }

    nonisolated static func projectMessages(_ window: MacCanonicalConversationWindow, databaseURL: URL? = nil,
        sourceOwner: AppleConversationSourceOwner? = nil, disclosedJournalText: [String: String]? = nil) throws -> [MacChatMessage] {
        let deferredIDs = Set(window.deferredTextParts.map(\.messageID))
        // A journal-owned row intentionally has no inline body. Validate its
        // owner before applying inline visibility rules, not after discarding it.
        var journalIDs = Set<String>()
        for cursor in window.assistantJournalHeads {
            guard cursor.identity.conversation_id == window.projection.conversationID,
                  journalIDs.insert(cursor.identity.assistant_message_id).inserted,
                  window.projection.messages.contains(where: {
                      $0.messageID == cursor.identity.assistant_message_id && $0.role == .assistant
                  }) else { throw MacApplicationServiceError.invalidResponse }
        }
        guard disclosedJournalText.map({ Set($0.keys) == journalIDs }) ?? (journalIDs.isEmpty || databaseURL != nil) else {
            throw MacApplicationServiceError.invalidResponse
        }
        var messages = try projectMessages(window.projection, deferredMessageIDs: deferredIDs,
                                           journalMessageIDs: journalIDs)
        if let disclosedJournalText {
            for index in messages.indices {
                if let id = messages[index].canonicalMessageID, let text = disclosedJournalText[id], !text.isEmpty {
                    messages[index].scopedJournalText = text
                    messages[index].text = text
                }
            }
        }
        if let databaseURL {
            // Presentation residency only; source/Host access remains checked
            // by the original operation port when a reader/action is used.
            let source = MacCanonicalPresentationSource(databaseURL: databaseURL,
                sourceOwner: try sourceOwner ?? MacApplicationPort.pooled(databaseURL: databaseURL)
                    .conversationSourceOwner(conversationID: window.projection.conversationID))
            for index in messages.indices { messages[index].canonicalPresentation?.source = source }
            var seen = Set<UUID>()
            for cursor in window.assistantJournalHeads {
                guard cursor.identity.conversation_id == window.projection.conversationID,
                      let id = MacCanonicalMessageIdentity.stableID(cursor.identity.assistant_message_id),
                      seen.insert(id).inserted,
                      let index = messages.firstIndex(where: { $0.id == id && $0.role == .assistant }) else {
                    throw MacApplicationServiceError.invalidResponse
                }
                messages[index].journalReference = MacJournalMessageReference(databaseURL: databaseURL, cursor: cursor)
            }
        }
        // Store independently reports Part lifecycle and current original-text
        // eligibility. A final Part alone does not authorize an unversioned read.
        let readableParts = Dictionary(uniqueKeysWithValues: window.projection.messages.map { message in
            (message.messageID, Set(message.parts.compactMap { part -> String? in
                switch part {
                case .text(let text): return text.isFinal ? text.partID : nil
                case .historical(let history):
                    return history.projection.canonicalKind == "text" ? history.partID : nil
                default: return nil
                }
            }))
        })
        for index in messages.indices {
            if let canonical = window.projection.messages.first(where: {
                MacCanonicalMessageIdentity.stableID($0.messageID) == messages[index].id
            }) {
                messages[index].historicalDetails = canonical.parts.compactMap { part in
                    guard case .historical(let history) = part else { return nil }
                    return MacHistoricalPartSelection(owner: .init(
                        conversationID: window.projection.conversationID,
                        messageID: canonical.messageID, partID: history.partID),
                        canonicalRevision: history.projection.canonicalRevision,
                        windowSequence: window.eventSequence)
                }
            }
            let parts = window.deferredTextParts.filter {
                MacCanonicalMessageIdentity.stableID($0.messageID) == messages[index].id
                    && $0.isFinal
                    && $0.canReadOriginal
                    && readableParts[$0.messageID]?.contains($0.partID) == true
            }
            if let first = parts.first {
                messages[index].deferredContent = MacDeferredMessageContent(
                    conversationID: window.projection.conversationID, messageID: first.messageID, parts: parts
                )
            }
        }
        return messages
    }

    nonisolated static func projectMessages(
        _ projection: MacCanonicalConversationProjectionV1,
        deferredMessageIDs: Set<String> = [],
        journalMessageIDs: Set<String> = []
    ) throws -> [MacChatMessage] {
        var messagesByID: [String: MacCanonicalConversationProjectionV1.Message] = [:]
        for message in projection.messages {
            guard messagesByID.updateValue(message, forKey: message.messageID) == nil else {
                throw DecodingError.dataCorrupted(.init(
                    codingPath: [],
                    debugDescription: "Conversation projection contains duplicate message identity \(message.messageID)."
                ))
            }
        }
        var orderedIDs = projection.surface.committedMessageIDs
        if let liveMessageID = projection.surface.liveMessageID {
            orderedIDs.append(liveMessageID)
        }
        guard Set(orderedIDs).count == orderedIDs.count,
              Set(orderedIDs) == Set(messagesByID.keys) else {
            throw DecodingError.dataCorrupted(.init(
                codingPath: [],
                debugDescription: "Conversation surface does not cover the projected message set exactly."
            ))
        }
        return try orderedIDs.compactMap { messageID in
            guard let message = messagesByID[messageID] else { return nil }
            // System messages remain available in the canonical projection for
            // audit and replay, but are not user-visible chat timeline rows.
            guard message.role != .system else { return nil }
            let hasVisiblePart = message.parts.contains { part in
                switch part {
                case let .text(value):
                    return value.isDisclosed && !value.markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                case let .historical(value):
                    if value.projection.canonicalKind == "text" {
                        return !(value.projection.visibleText ?? "")
                            .trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    }
                    if value.projection.canonicalKind == "reasoning" {
                        return !(value.projection.decodedText ?? "")
                            .trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    }
                    if value.projection.canonicalKind == "tool" {
                        return historicalTool(value) != nil
                    }
                    // Unsupported envelopes and legacy tool-shaped metadata
                    // remain available through the explicit history reader.
                    // They do not create empty rows in the transcript.
                    return false
                case let .tool(value):
                    return !MacToolTraceDisplayPolicy.isProtocolPlumbingTool(value.capabilityID)
                default:
                    return true
                }
            }
            let showsCanonicalPlaceholder = message.messageID == projection.surface.liveMessageID
                && projection.surface.showAssistantPlaceholder
            guard message.role != .assistant
                    || hasVisiblePart
                    || showsCanonicalPlaceholder
                    || message.state == .failed
                    || message.state == .cancelled
                    || journalMessageIDs.contains(messageID)
                    || deferredMessageIDs.contains(messageID) else {
                return nil
            }
            return try projectMessage(
                message,
                showAssistantPlaceholder: showsCanonicalPlaceholder
            )
        }
    }

    nonisolated static func projectMessage(
        _ message: MacCanonicalConversationProjectionV1.Message,
        showAssistantPlaceholder: Bool = false
    ) throws -> MacChatMessage {
            for case .tool(let tool) in message.parts {
                if let fullOutput = tool.fullOutput,
                   fullOutput.messageID != message.messageID || fullOutput.partID != tool.partID || fullOutput.toolCallID != tool.toolCallID {
                    throw MacApplicationPortError.rejected("Full result belongs to another canonical Tool Part.")
                }
            }
            let role: MacChatMessage.Role
            switch message.role {
            case .user: role = .user
            case .assistant: role = .assistant
            case .system: role = .system
            }

            let text = message.parts.compactMap { part -> String? in
                switch part {
                case let .text(value): return value.isDisclosed ? value.markdown : nil
                case let .uiAction(value): return value.summary
                // Historical protocol status belongs in the explicit details
                // reader. Only recovered canonical prose belongs in a chat
                // bubble; otherwise status/schema fields leak into user text.
                case let .historical(value):
                    return ["text", "ui_action"].contains(value.projection.canonicalKind)
                        ? value.projection.visibleText
                        : nil
                default: return nil
                }
            }.joined()
            let attachments = message.parts.compactMap { part -> (String, URL, String)? in
                guard case let .attachment(value) = part,
                      let url = URL(string: value.uri) else { return nil }
                return (value.name, url, part.partID)
            }
            let attachmentMetadata = message.parts.compactMap { part -> MacCorePartArtifact? in
                guard case let .attachment(value) = part else { return nil }
                return MacCorePartArtifact(uri: value.uri, name: value.name,
                    mimeType: value.mimeType, operation: value.operation)
            }
            let hasSemanticAssistantParts = message.parts.contains { part in
                switch part {
                case .text, .attachment:
                    false
                case let .historical(value):
                    (value.projection.canonicalKind == "reasoning"
                        && value.projection.decodedText != nil)
                        || historicalTool(value) != nil
                default:
                    true
                }
            }
            // Streaming overlays keep their semantic node tree until the turn
            // completes. A cold, completed text-only message has no mutable
            // tail, so rebuilding thousands of reveal nodes is wasted work and
            // makes large conversation switching proportional to every phrase.
            // Render that immutable document directly; retain a presentation
            // only when typed reasoning/tool/source Parts require one.
            let hasAssistantPresentation = hasSemanticAssistantParts
            let presentation: MacAssistantPresentation?
            if role == .assistant && hasAssistantPresentation {
                presentation = projectAssistantPresentation(message)
            } else if role == .assistant && showAssistantPlaceholder {
                presentation = .processing()
            } else {
                presentation = nil
            }
            return MacChatMessage(
                id: MacCanonicalMessageIdentity.stableID(message.messageID) ?? UUID(),
                role: role,
                text: text,
                createdAt: date(milliseconds: message.createdAtMs),
                attachmentNames: attachments.map(\.0),
                attachmentURLs: attachments.map(\.1),
                attachmentMetadata: attachmentMetadata,
                attachmentPartIDs: attachments.map(\.2),
                presentation: presentation,
                deliveryState: deliveryState(message.state),
                canonicalItemIDs: Set([message.messageID] + message.parts.map(\.partID)),
                canonicalMessageID: message.messageID,
                canonicalPresentation: .init(message: message),
                uiSurfaceParts: message.parts.compactMap { if case .uiSurface(let value) = $0 { return value }; return nil },
                uiHistoryReferences: message.parts.compactMap {
                    if case .historical(let value) = $0, let reference = value.projection.uiSurfaceReference,
                       reference.identity.owner.message_id == message.messageID { return reference }
                    return nil
                },
                replyAttribution: message.replyAttribution
            )
    }

    nonisolated private static func deliveryState(_ state: MacCanonicalConversationProjectionV1.MessageState) -> MacChatMessage.DeliveryState {
        switch state { case .pending, .running: .running; case .completed: .completed; case .failed: .failed; case .cancelled: .cancelled }
    }

    nonisolated private static func projectAssistantPresentation(_ message: MacCanonicalConversationProjectionV1.Message) -> MacAssistantPresentation {
        var presentation = MacAssistantPresentation.processing()
        var assembler = MacSemanticStreamAssembler(identitySeed: MacCanonicalMessageIdentity.stableID(message.messageID)?.uuidString)
        var evidence: [MacCoreEvidencePart] = [], hasAssistantText = false

        for part in message.parts {
            switch part {
            case let .historical(value):
                if let text = value.projection.visibleText, value.projection.canonicalKind == "text" {
                    hasAssistantText = true; presentation.append(assembler.append(text))
                } else if let text = value.projection.decodedText, value.projection.canonicalKind == "reasoning" {
                    presentation.upsertCoreThinking(partID: value.partID, title: String(localized: "Thinking Process"), detail: text, isComplete: true)
                } else if let tool = historicalTool(value) {
                    presentation.upsertTool(externalID: value.partID, title: tool.capabilityID, detail: tool.output ?? tool.input,
                        state: tool.state, arguments: tool.input, result: tool.output, affectedFiles: tool.affectedFiles)
                }
            case let .text(value):
                guard value.isDisclosed, !value.markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { continue }
                hasAssistantText = true; presentation.append(assembler.append(value.markdown))
            case let .reasoning(value):
                let state = traceState(value.state)
                presentation.upsertCoreThinking(partID: value.partID, title: value.title, detail: value.summary ?? "", isComplete: state.isTerminal)
                if let index = presentation.traceItems.firstIndex(where: { $0.externalID == value.partID && $0.kind == .thinking }) {
                    presentation.traceItems[index].state = state
                }
            case let .tool(value):
                guard !MacToolTraceDisplayPolicy.isProtocolPlumbingTool(value.capabilityID) else { continue }
                let output = value.output?.displayString ?? value.outputPreview
                let isSkipped = value.state == .failed && output?.contains("tool_execution_skipped") == true
                presentation.upsertCanonicalTool(
                    partID: value.partID, title: value.title, input: value.input.displayString,
                    state: isSkipped ? .completed : traceState(value.state),
                    metadata: MacAssistantToolMetadata(toolCallID: value.toolCallID, capabilityID: value.capabilityID,
                        origin: value.origin, permission: value.permission, summary: value.summary, outputPreview: value.outputPreview,
                        output: value.output, fullOutput: value.fullOutput, artifacts: value.artifacts,
                        startedAtMs: value.startedAtMs, finishedAtMs: value.finishedAtMs),
                    affectedFiles: Array(Set((value.affectedResources.map(\.uri) + value.artifacts.map(\.uri)).compactMap { filePath(fromResourceURI: $0) })).sorted())
            case let .source(value):
                evidence.append(MacCoreEvidencePart(kind: "source", id: value.partID, messageID: message.messageID, turnID: nil,
                    sourceID: value.sourceID, citationID: nil, title: value.title, uri: value.uri, mimeType: value.mimeType,
                    location: nil, range: nil, evidence: value.evidence))
            case let .citation(value):
                evidence.append(MacCoreEvidencePart(kind: "citation", id: value.partID, messageID: message.messageID, turnID: nil,
                    sourceID: value.sourceID, citationID: value.citationID, title: value.title, uri: value.uri, mimeType: value.mimeType,
                    location: value.location, range: ifPresentRange(value.rangeStart, value.rangeEnd), evidence: nil, originToolCallID: value.originToolCallID))
            case let .task(value):
                presentation.upsertStatus(externalID: value.partID, title: value.displayKey,
                    detail: value.currentStep ?? value.progress.map { "\(Int($0 * 100))%" } ?? value.resultRef ?? "", state: traceState(value.state))
            case let .skill(value):
                presentation.upsertTool(externalID: value.partID, title: value.displayName,
                    detail: value.failure ?? value.resultRef ?? "", state: traceState(value.state), result: value.resultRef)
            case let .modelAttempt(value):
                let attempt = AppleModelAttemptPresentation(state: value.state.rawValue, provider: value.provider, model: value.model,
                    successorAttemptID: value.fallbackAttemptID, successorProvider: value.fallbackProvider, successorModel: value.fallbackModel)
                let details = [attempt.modelName, value.failure.message, attempt.successorModelName ?? ""].filter { !$0.isEmpty }.joined(separator: "\n")
                let status: MacAssistantTrace.State = switch attempt.kind {
                case .failed: .failed; case .cancelled: .cancelled; case .pending, .running: .running
                case .waiting: .waiting; case .completed: .completed; case .restarted, .routeChanged, .recorded: .incomplete
                }
                presentation.upsertStatus(externalID: value.partID, title: attempt.title(), detail: details, state: status)
            case let .compaction(value):
                presentation.upsertCompactionReference(.init(id: value.partID, summary: value.summary, sourceItemIDs: value.sourceItemIDs, sourceFingerprint: value.sourceFingerprint))
                presentation.upsertStatus(externalID: value.partID, title: String(localized: "Context compacted"), detail: value.summary, state: .completed)
            case let .error(value):
                presentation.upsertStatus(externalID: value.partID, title: String(localized: String.LocalizationValue(value.displayKey), table: "Chat"),
                    detail: value.message ?? value.code, state: value.code == "run_cancelled" ? .cancelled : value.recoverable ? .waiting : .failed)
            case .attachment, .uiSurface, .uiAction: continue
            }
        }
        if !hasAssistantText, message.state == .cancelled { presentation.append(assembler.append(String(localized: "Stopped"))) }
        presentation.append(assembler.finish()); presentation.updateMutableTextNode(nil)
        presentation.replaceSourceReferences(MacCoreSourceProjection.project(evidence, messageID: message.messageID))
        if message.state != .running && message.state != .pending { presentation.finish(finishedAt: nil) }
        return presentation
    }

    nonisolated private static func traceState(_ state: MacCanonicalConversationProjectionV1.ActivityState) -> MacAssistantTrace.State {
        switch state {
        case .pending, .running: .running; case .waitingForPermission, .waitingForInput: .waiting
        case .completed: .completed; case .sealed: .incomplete; case .cancelled: .cancelled; case .failed: .failed
        }
    }

    private struct HistoricalTool {
        let capabilityID: String; let state: MacAssistantTrace.State; let input: String; let output: String?; let affectedFiles: [String]
    }

    nonisolated private static func historicalTool(_ part: MacCanonicalConversationProjectionV1.HistoricalPart) -> HistoricalTool? {
        let p = part.projection
        guard p.canonicalKind == "tool", p.binding == "canonical",
              p.status.state == .supported || p.status.state == .deferred,
              p.schema == "agent_part" || p.schema == "message_part_view",
              let capabilityID = historicalString("capability_id", in: p), !capabilityID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let stateValue = historicalString("state", in: p), let state = MacCanonicalConversationProjectionV1.ActivityState(rawValue: stateValue),
              historicalString(p.schema == "agent_part" ? "call_id" : "tool_call_id", in: p) != nil,
              let input = historicalValue("input", in: p), !MacToolTraceDisplayPolicy.isProtocolPlumbingTool(capabilityID) else { return nil }
        let output = historicalValue(p.schema == "agent_part" ? "output_preview" : "output", in: p)?.displayString
        let resolvedState = state == .failed && output?.contains("tool_execution_skipped") == true ? MacAssistantTrace.State.completed : traceState(state)
        return HistoricalTool(capabilityID: capabilityID, state: resolvedState, input: input.displayString, output: output,
            affectedFiles: historicalFilePaths(p.schema == "agent_part" ? "artifacts" : "affected_resources", in: p))
    }

    nonisolated private static func historicalValue(_ name: String, in p: MacCanonicalConversationProjectionV1.HistoricalProjection) -> MacCanonicalJSONValue? {
        guard case let .complete(value)? = p.fields[name] else { return nil }; return value
    }
    nonisolated private static func historicalString(_ name: String, in p: MacCanonicalConversationProjectionV1.HistoricalProjection) -> String? {
        guard case let .string(value)? = historicalValue(name, in: p) else { return nil }; return value
    }
    nonisolated private static func historicalFilePaths(_ name: String, in p: MacCanonicalConversationProjectionV1.HistoricalProjection) -> [String] {
        guard case let .array(resources)? = historicalValue(name, in: p) else { return [] }
        return resources.compactMap { if case let .object(fields) = $0, case let .string(uri)? = fields["uri"] { return filePath(fromResourceURI: uri) }; return nil }
    }
    nonisolated private static func filePath(fromResourceURI uri: String) -> String? {
        guard let url = URL(string: uri), url.isFileURL else { return nil }; return url.standardizedFileURL.path
    }
    nonisolated private static func ifPresentRange(_ start: UInt64?, _ end: UInt64?) -> MacCoreCitationRange? {
        guard let start, let end else { return nil }; return MacCoreCitationRange(start: start, end: end)
    }
    nonisolated private static func milliseconds(_ date: Date) -> Int64 { Int64((date.timeIntervalSince1970 * 1_000).rounded()) }
    nonisolated private static func date(milliseconds: Int64) -> Date { Date(timeIntervalSince1970: TimeInterval(milliseconds) / 1_000) }
}

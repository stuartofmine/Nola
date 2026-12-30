// SPDX-License-Identifier: AGPL-3.0-only
// Thin iOS adapter for the canonical Application command boundary.

import Foundation
#if canImport(NolaCore)
import NolaCore
#endif

enum IOSApplicationRuntimeError: Error {
    case applicationUnavailable
    case incompatibleABI(UInt32)
    case incompatibleServiceProtocol(expected: UInt32, actual: UInt32)
    case openFailed(String)
    case outcomePending(String)
    case invalidResponse
    case rejected(String)
    case revisionConflict(scope: String, expected: UInt64, actual: UInt64)
}

extension IOSApplicationRuntimeError: LocalizedError {
    nonisolated static func localizedCoreMessage(_ message: String) -> String {
        switch message {
        case "workspace_unavailable": String(localized: "runtime.error.workspace_unavailable")
        default: message
        }
    }

    var errorDescription: String? {
        switch self {
        case .applicationUnavailable:
            return NSLocalizedString("runtime.error.application_unavailable", value: "The Nola Application runtime is unavailable.", comment: "Application runtime unavailable error")
        case .incompatibleABI(let version):
            return String(format: NSLocalizedString("runtime.error.incompatible_abi", value: "The Nola Application runtime ABI is incompatible (received %u).", comment: "Incompatible application runtime ABI error"), version)
        case .incompatibleServiceProtocol(let expected, let actual):
            return String(format: NSLocalizedString("runtime.error.incompatible_service_protocol", value: "The Nola Application service protocol is incompatible (expected %u, received %u).", comment: "Incompatible application service protocol error"), expected, actual)
        case .openFailed(let detail):
            return String(format: NSLocalizedString("runtime.error.open_failed", value: "The Nola Application store could not be opened: %@", comment: "Application store open failure"), detail)
        case .outcomePending:
            return String(localized: "The result is still unconfirmed. Refresh before trying again.")
        case .invalidResponse:
            return NSLocalizedString("runtime.error.invalid_response", value: "The Nola Application runtime returned an invalid response.", comment: "Invalid application runtime response error")
        case .rejected(let detail):
            if let known = AppleMainExpertDispatchRejection(rawValue: detail)?.localizedDescription { return known }
            let trimmed = detail.trimmingCharacters(in: .whitespacesAndNewlines)
            if let data = trimmed.data(using: .utf8) {
                if let canonical = AppleCanonicalError.decodeFromErrorPayload(data),
                   !canonical.userMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    return Self.localizedCoreMessage(canonical.userMessage)
                }
                if trimmed.hasPrefix("{"), let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                    let msg = (object["user_message"] as? String) ?? ((object["error_detail"] as? [String: Any])?["user_message"] as? String)
                    if let msg, !msg.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return Self.localizedCoreMessage(msg) }
                }
            }
            return trimmed.isEmpty ? String(localized: "The request could not be completed.") : Self.localizedCoreMessage(trimmed)
        case .revisionConflict(let scope, let expected, let actual):
            return String(format: String(localized: "The operation conflicted with a newer revision of %@ (%llu expected, %llu current)."), scope, expected, actual)
        }
    }
}

typealias IOSCanonicalDataSourceKind = AppleCanonicalDataSourceKind
typealias IOSCanonicalDataSourceLocationKind = AppleCanonicalDataSourceLocationKind
typealias IOSCanonicalDataSourceConfiguration = AppleCanonicalDataSourceConfiguration
typealias IOSCanonicalDataSourceAuthorization = AppleCanonicalDataSourceAuthorization
typealias IOSCanonicalDataSourceFreshnessPolicy = AppleCanonicalDataSourceFreshnessPolicy
typealias IOSCanonicalDataSourceContentReference = AppleCanonicalDataSourceContentReference
typealias IOSCanonicalDataSource = AppleCanonicalDataSource
typealias IOSCanonicalDataSourceDraft = AppleCanonicalDataSourceDraft
typealias IOSCanonicalDataSourceConfigurationUpdate = AppleCanonicalDataSourceConfigurationUpdate
typealias IOSCanonicalProductSetting = AppleCanonicalProductSetting
typealias IOSCanonicalModelProfile = AppleCanonicalModelProfile
typealias IOSCanonicalMemoryRecord = AppleCanonicalMemoryRecord
typealias IOSCanonicalMCPServer = AppleCanonicalMCPServer
typealias IOSCanonicalConversationPart = AppleCanonicalConversationPart
typealias IOSCanonicalConversationMessage = AppleCanonicalConversationMessage
typealias IOSCanonicalConversation = AppleCanonicalConversation
typealias IOSConfigurationCommitResult = AppleConfigurationCommitResult
typealias IOSCanonicalConversationSummary = AppleCanonicalConversationSummary
typealias IOSCanonicalDataSourceOverride = AppleCanonicalDataSourceOverride

nonisolated struct IOSCanonicalDataSourceSubmission {
    let draft: IOSCanonicalDataSourceDraft
    let validationContract: [String: AgentCoreDataSourceJSON]?
    let enabled: Bool
}

nonisolated struct IOSCanonicalAutomationDefinition: Codable, Equatable {
    let id, name, scheduleFormat: String; let enabled: Bool; let revision: Int64
    let executionSpec: IOSAutomationDefinitionSpec; let metadataJSON: String
    let createdAtMs, updatedAtMs: Int64; let deletedAtMs: Int64?
    private enum CodingKeys: String, CodingKey {
        case id, name, enabled, revision
        case executionSpec = "execution_spec", scheduleFormat = "schedule_format", metadataJSON = "metadata_json"
        case createdAtMs = "created_at_ms", updatedAtMs = "updated_at_ms", deletedAtMs = "deleted_at_ms"
    }
}

nonisolated struct IOSCanonicalDataSourceUsage: Codable, Equatable {
    let id, sourceID, sourceTitle, consumer, purpose: String
    let conversationID: String?; let disclosedToCloud: Bool?
    let metadata: [String: AgentCoreDataSourceJSON]; let usedAtMs: Int64
    enum CodingKeys: String, CodingKey {
        case id, consumer, purpose, metadata
        case sourceID = "source_id", sourceTitle = "source_title", conversationID = "conversation_id"
        case disclosedToCloud = "disclosed_to_cloud", usedAtMs = "used_at_ms"
    }
}

nonisolated struct IOSCanonicalMemoryNamespace: Codable, Equatable { let kind: String; let name: String? }
nonisolated struct IOSCanonicalMemoryRetention: Codable, Equatable {
    let mode: String; let expiresAt: String?
    enum CodingKeys: String, CodingKey { case mode; case expiresAt = "expires_at" }
}
nonisolated struct IOSCanonicalMemoryProvenance: Codable, Equatable {
    let kind, source: String; let sessionID, turnID: String?; let itemIDs: [String]; let observedAt: String?
    enum CodingKeys: String, CodingKey {
        case kind, source
        case sessionID = "session_id", turnID = "turn_id", itemIDs = "item_ids", observedAt = "observed_at"
    }
}

nonisolated struct IOSCanonicalSemanticMemoryRecord: Codable, Equatable {
    let id: String; let owner: CoreMemoryOwner; let namespace: IOSCanonicalMemoryNamespace
    let scope, kind, content: String; let summary: String?; let tags: [String]
    let confidence, importance: Double; let sensitivity: String?
    let retention: IOSCanonicalMemoryRetention; let supersedes: [String]; let provenance: IOSCanonicalMemoryProvenance

    init(id: String, owner: CoreMemoryOwner, namespace: IOSCanonicalMemoryNamespace, scope: String, kind: String, content: String, summary: String?, tags: [String], confidence: Double, importance: Double, sensitivity: String?, retention: IOSCanonicalMemoryRetention, supersedes: [String], provenance: IOSCanonicalMemoryProvenance) {
        self.id = id; self.owner = owner; self.namespace = namespace; self.scope = scope; self.kind = kind
        self.content = content; self.summary = summary; self.tags = tags; self.confidence = confidence
        self.importance = importance; self.sensitivity = sensitivity; self.retention = retention
        self.supersedes = supersedes; self.provenance = provenance
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id); owner = try c.decode(CoreMemoryOwner.self, forKey: .owner)
        namespace = try c.decode(IOSCanonicalMemoryNamespace.self, forKey: .namespace)
        scope = try c.decode(String.self, forKey: .scope); kind = try c.decode(String.self, forKey: .kind)
        content = try c.decode(String.self, forKey: .content); summary = try c.decodeIfPresent(String.self, forKey: .summary)
        tags = try c.decodeIfPresent([String].self, forKey: .tags) ?? []
        confidence = try c.decodeIfPresent(Double.self, forKey: .confidence) ?? 1.0
        importance = try c.decodeIfPresent(Double.self, forKey: .importance) ?? 0.5
        sensitivity = try c.decodeIfPresent(String.self, forKey: .sensitivity)
        retention = try c.decode(IOSCanonicalMemoryRetention.self, forKey: .retention)
        supersedes = try c.decodeIfPresent([String].self, forKey: .supersedes) ?? []
        provenance = try c.decode(IOSCanonicalMemoryProvenance.self, forKey: .provenance)
    }
}

nonisolated struct IOSCanonicalMemoryCandidate: Codable, Equatable {
    let record: IOSCanonicalSemanticMemoryRecord; let quality: IOSCanonicalMemoryQuality?; let proposedAtMs: Int64
    var id: String { record.id }
    enum CodingKeys: String, CodingKey { case record, quality; case proposedAtMs = "proposed_at_ms" }
}

nonisolated struct IOSCanonicalMemoryQuality: Codable, Equatable { let applicable, durable, legible: Bool; let rationale: String }

nonisolated struct IOSContextCompactionSource: Codable, Equatable {
    let conversation_id: String; let message_count: Int; let source_fingerprint, context_fingerprint: String
}

nonisolated extension AppleConfigurationCommitResult {
    func requireCommitted() throws {
        guard status == .committed, snapshot != nil else {
            throw IOSApplicationRuntimeError.rejected(status == .conflict
                ? "Conversation configuration changed; your edit is retained. Reload before saving."
                : "Conversation is unavailable.")
        }
    }
}

nonisolated final class IOSApplicationRuntime: AppleApplicationCommandExecutor, CoreModelStreamSource, @unchecked Sendable {
    static let expectedABI: UInt32 = 1
    static let expectedServiceProtocol: UInt32 = 1
    static var isAvailable: Bool {
        #if canImport(NolaCore)
        nola_core_application_abi_version() == expectedABI && nola_core_application_service_protocol_version() == expectedServiceProtocol
        #else
        false
        #endif
    }
    static let defaultDatabaseURL: URL = {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Nola", isDirectory: true)
            .appendingPathComponent("nola-product.db", isDirectory: false)
    }()
    private static let sharedLock = NSLock()
    nonisolated(unsafe) private static var installedShared: IOSApplicationRuntime?
    nonisolated(unsafe) private static var defaultSharedResult: Result<IOSApplicationRuntime, Error>?
    static var shared: IOSApplicationRuntime? { try? requireShared() }

    /// Preserve the original failure. Retry is explicit and never replaces or
    /// converts the product database when its schema is incompatible.
    static func requireShared(retry: Bool = false) throws -> IOSApplicationRuntime {
        sharedLock.lock(); defer { sharedLock.unlock() }
        if let installedShared { return installedShared }
        if retry, case .failure? = defaultSharedResult { defaultSharedResult = nil }
        if let result = defaultSharedResult { return try result.get() }
        let result = Result { try IOSApplicationRuntime(databaseURL: defaultDatabaseURL) }
        defaultSharedResult = result
        return try result.get()
    }

    static func installShared(_ runtime: IOSApplicationRuntime?) {
        sharedLock.lock(); installedShared = runtime; sharedLock.unlock()
    }

    let databaseURL: URL
    let dataSourceContentDirectory: URL
    private let lock = NSLock()
    private let pendingCommandJournal: ApplePendingCommandJournal
    private let expertHostJournal: ApplePendingCommandJournal
    #if canImport(NolaCore)
    private var handle: OpaquePointer?
    #endif

    func withIntelligenceHandle<Result>(_ operation: (OpaquePointer) -> Result?) -> Result? {
        #if canImport(NolaCore)
        lock.lock(); defer { lock.unlock() }
        return handle.flatMap(operation)
        #else
        return nil
        #endif
    }

    /// Stream factories borrow a shared Rust application only while starting.
    /// It is immutable after init and released in deinit. A credential refresh
    /// during startup must not hold the command lock used by the UI.
    func withStreamHandle<Result>(_ operation: (OpaquePointer) -> Result?) -> Result? {
        #if canImport(NolaCore)
        return withExtendedLifetime(self) { handle.flatMap(operation) }
        #else
        return nil
        #endif
    }

    func startModelStream(_ request: Data) throws -> OpaquePointer {
        #if canImport(NolaCore)
        var error: UnsafeMutablePointer<CChar>?
        defer { if let error { nola_core_free_c_string(error) } }
        let stream = withStreamHandle { application in
            request.withUnsafeBytes { bytes in
                nola_core_application_llm_stream_start(application, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, &error)
            }
        }
        guard let stream else {
            guard let error else { throw NolaError.llm(.notConfigured) }
            let reason = String(cString: error)
            throw reason.hasPrefix("chatgpt_plan ") ? IOSChatGPTPlanError(coreCode: reason) : NolaError.llm(.invalidInput(reason: reason))
        }
        return stream
        #else
        throw NolaError.llm(.notConfigured)
        #endif
    }

    private let expertHostAcknowledgementObserver: (@Sendable (Data, Data) throws -> Void)?
    private let childPumpObserver: (@Sendable (AppleChildPump) -> Void)?

    init(databaseURL: URL, expertHostAcknowledgementObserver: (@Sendable (Data, Data) throws -> Void)? = nil,
         childPumpObserver: (@Sendable (AppleChildPump) -> Void)? = nil) throws {
        self.expertHostAcknowledgementObserver = expertHostAcknowledgementObserver
        self.childPumpObserver = childPumpObserver
        self.databaseURL = databaseURL.standardizedFileURL
        pendingCommandJournal = ApplePendingCommandJournal(databaseURL: databaseURL, namespace: .application, validateOwners: IOSPendingCommandOwner.validateJournalOwners)
        expertHostJournal = ApplePendingCommandJournal(databaseURL: databaseURL, namespace: .expertHost, validateOwners: AppleExpertHostIntentScope.validateJournalOwners)
        dataSourceContentDirectory = databaseURL.deletingLastPathComponent().appendingPathComponent("DataSourceContent", isDirectory: true)
        #if canImport(NolaCore)
        let abi = nola_core_application_abi_version()
        guard abi == Self.expectedABI else { throw IOSApplicationRuntimeError.incompatibleABI(abi) }
        let serviceProtocol = nola_core_application_service_protocol_version()
        guard serviceProtocol == Self.expectedServiceProtocol else {
            throw IOSApplicationRuntimeError.incompatibleServiceProtocol(expected: Self.expectedServiceProtocol, actual: serviceProtocol)
        }
        try FileManager.default.createDirectory(at: databaseURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        let path = Data(databaseURL.path.utf8)
        handle = path.withUnsafeBytes { nola_core_application_open($0.bindMemory(to: UInt8.self).baseAddress, $0.count) }
        guard handle != nil else {
            let detail = nola_core_application_last_open_error().map { String(cString: $0) } ?? "unknown Core error"
            throw IOSApplicationRuntimeError.openFailed("\(databaseURL.path): \(detail)")
        }
        do { try recoverPendingCommands() }
        catch {
            if let handle { nola_core_application_free(handle) }
            handle = nil; throw error
        }
        installRelayTransportHooks()
        #else
        throw IOSApplicationRuntimeError.applicationUnavailable
        #endif
    }

    private func installRelayTransportHooks() {
        NolaRelayClientTransport.tunnelStarter = { [weak self] pairingURL in
            guard let self else { throw IOSApplicationRuntimeError.applicationUnavailable }
            struct StartCmd: Encodable, Sendable {
                let type = "relay_client_start"
                let pairing_url: String
            }
            struct StartResult: Decodable, Sendable {
                let tunnel_id: String
                let local_origin: String
                let logical_origin: String?
                let local_access_token: String
                let room_id: String
            }
            // Core waits synchronously for its default-QoS network thread. Suspend
            // the caller instead of blocking a user-initiated Swift executor thread.
            try Task.checkCancellation()
            let res: StartResult = try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .default).async(qos: .default, flags: .enforceQoS) {
                    continuation.resume(with: Result {
                        try self.executeMutation(StartCmd(pairing_url: pairingURL))
                    })
                }
            }
            guard !res.tunnel_id.isEmpty, !res.local_access_token.isEmpty,
                  res.room_id == AppleHostConnectionSetup.extractRelayRoomID(pairingURL),
                  let localURL = AppleHostConnectionSetup.endpoint(res.local_origin),
                  localURL.scheme == "http", localURL.host == "127.0.0.1", localURL.port != nil,
                  localURL.path.isEmpty || localURL.path == "/",
                  let logicalURL = AppleHostConnectionSetup.relayLogicalOrigin(roomID: res.room_id),
                  res.logical_origin == nil || res.logical_origin == logicalURL.absoluteString else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            return NolaRelayTunnelEndpoint(
                tunnelID: res.tunnel_id,
                localOrigin: localURL,
                logicalOrigin: logicalURL,
                localAccessToken: res.local_access_token,
                roomID: res.room_id
            )
        }
        NolaRelayClientTransport.tunnelStopper = { [weak self] tunnelID in
            guard let self else { return }
            struct StopCmd: Encodable, Sendable {
                let type = "relay_client_stop"
                let tunnel_id: String?
            }
            struct StopResult: Decodable, Sendable { let ok: Bool? }
            let _: StopResult? = try? await self.executeMutationAsync(StopCmd(tunnel_id: tunnelID))
        }
    }

    deinit {
        #if canImport(NolaCore)
        if let handle { nola_core_application_free(handle) }
        #endif
    }

    // MARK: - Generic Query / Mutation & Nonisolated Async Offload Helpers

    func executeQuery<Command: Encodable, Result: Decodable>(_ command: Command) throws -> Result {
        try executeMutation(command)
    }

    func executeMutation<Command: Encodable, Result: Decodable>(
        _ command: Command,
        requestID: String = UUID().uuidString.lowercased()
    ) throws -> Result {
        let receipt = try submitReceipt(command, requestID: requestID)
        guard let result = receipt["result"] else { throw IOSApplicationRuntimeError.invalidResponse }
        return try Self.decodeFoundation(Result.self, from: result)
    }

    private static func decodeFoundation<T: Decodable>(_ type: T.Type, from object: Any) throws -> T {
        try AppleJSONCodec.decoder.decode(type, from: JSONSerialization.data(withJSONObject: object, options: [.fragmentsAllowed]))
    }

    private static func encodeToFoundation<T: Encodable>(_ value: T) throws -> Any {
        try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(value))
    }

    private func runDetached<T: Sendable>(
        priority: TaskPriority = .userInitiated,
        _ operation: @escaping @Sendable (IOSApplicationRuntime) throws -> T
    ) async throws -> T {
        let runtime = self
        let task = Task.detached(priority: priority) {
            try Task.checkCancellation()
            return try operation(runtime)
        }
        return try await withTaskCancellationHandler(operation: { try await task.value }, onCancel: { task.cancel() })
    }

    nonisolated func executeQueryAsync<Command: Encodable & Sendable, Result: Decodable & Sendable>(_ command: Command) async throws -> Result {
        try await runDetached { try $0.executeQuery(command) }
    }

    nonisolated func executeMutationAsync<Command: Encodable & Sendable, Result: Decodable & Sendable>(
        _ command: Command, requestID: String = UUID().uuidString.lowercased()
    ) async throws -> Result {
        try await runDetached { try $0.executeMutation(command, requestID: requestID) }
    }

    nonisolated func loadConversationAsync(id: String) async throws -> IOSCanonicalConversation? {
        try await runDetached { try $0.loadConversation(id: id) }
    }

    nonisolated func loadConversationHeaderAsync(id: String, includeSourceOverrides: Bool = false) async throws -> IOSCanonicalConversation? {
        try await runDetached { try $0.loadConversationHeader(id: id, includeSourceOverrides: includeSourceOverrides) }
    }

    nonisolated func loadConversationTailAsync(id: String) async throws -> IOSCanonicalConversation? {
        try await runDetached { try $0.loadConversationTail(id: id) }
    }

    nonisolated func loadConversationProjectionV1Async(id: String) async throws -> IOSConversationProjectionV1 {
        try await runDetached { try $0.loadConversationProjectionV1(id: id) }
    }

    nonisolated func loadConversationProjectionWindowV1Async(
        id: String, beforeOrdinal: Int64?, limit: Int, contentByteLimit: Int
    ) async throws -> IOSConversationProjectionWindowV1 {
        try await runDetached {
            try $0.loadConversationProjectionWindowV1(id: id, beforeOrdinal: beforeOrdinal, limit: limit, contentByteLimit: contentByteLimit)
        }
    }

    func hasActiveConversationRun(id: UUID) async throws -> Bool {
        let window = try await loadConversationProjectionWindowV1Async(
            id: id.uuidString, beforeOrdinal: nil, limit: 1, contentByteLimit: 1_024
        )
        guard UUID(uuidString: window.projection.conversationID) == id else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return window.projection.activeRun != nil
    }

    nonisolated func listConversationsAsync() async throws -> [IOSCanonicalConversationSummary] {
        try await runDetached { try $0.listConversations() }
    }

    nonisolated func listRootConversationsAsync() async throws -> [IOSCanonicalConversationSummary] {
        try await runDetached { try $0.listRootConversations() }
    }

    nonisolated func conversationRuntimeSnapshotAsync(conversationID: String) async throws -> AppleConversationRuntimeSnapshot {
        try await runDetached { try $0.conversationRuntimeSnapshot(conversationID: conversationID) }
    }

    nonisolated func patchConversationControlStateAsync(
        conversationID: String, patch: AppleConversationControlPatch
    ) async throws -> AppleConversationRuntimeSnapshot {
        try await runDetached { try $0.patchConversationControlState(conversationID: conversationID, patch: patch) }
    }

    nonisolated func resolveDataSourcesAsync(
        conversationID: String, nowMs: Int64, disclosesToCloud: Bool = true
    ) async throws -> [IOSCanonicalDataSourceContextSelection] {
        try await runDetached { try $0.resolveDataSources(conversationID: conversationID, nowMs: nowMs, disclosesToCloud: disclosesToCloud) }
    }

    nonisolated func listMemoriesAsync(limit: Int = Int.max) async throws -> [IOSCanonicalMemoryRecord] {
        try await runDetached { try $0.listMemories(limit: limit) }
    }

    nonisolated func listDataSourceUsageAsync(limit: Int = 200) async throws -> [IOSCanonicalDataSourceUsage] {
        try await runDetached { try $0.listDataSourceUsage(limit: limit) }
    }

    nonisolated func listModelProfilesAsync() async throws -> [IOSCanonicalModelProfile] {
        try await runDetached { try $0.listModelProfiles() }
    }

    // MARK: - Domain Operations

    func saveDataSource(_ submission: IOSCanonicalDataSourceSubmission, expectedRevision: Int64? = nil) throws -> IOSCanonicalDataSource {
        let d = submission.draft
        let staged: IOSCanonicalDataSource = try expectedRevision.map {
            try updateDataSourceConfiguration(id: d.id, expectedRevision: $0, input: IOSCanonicalDataSourceConfigurationUpdate(
                name: d.name, kind: d.kind, configuration: d.configuration, accessPolicy: d.accessPolicy,
                authorization: d.authorization, freshnessPolicy: d.freshnessPolicy,
                capabilities: d.capabilities, privacy: d.privacy, updatedAtMs: d.updatedAtMs))
        } ?? createDataSourceDraft(d)
        guard let contract = submission.validationContract else { return staged }
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        let pending = try requestDataSourceValidation(id: staged.id, expectedRevision: staged.revision, requestedAtMs: now)
        guard let validationToken = pending.validation.validationToken else { throw IOSApplicationRuntimeError.invalidResponse }
        let validated: IOSCanonicalDataSource = try executeMutation(AppleDomainEnvelope.dataSource(
            AppleRecordDataSourceValidationCommand(id: staged.id, validationToken: validationToken,
                result: AppleDataSourceValidationSuccess(contract: contract), recordedAtMs: now)))
        return try setDataSourceDefaultEnabled(id: validated.id, expectedRevision: validated.revision, enabled: submission.enabled, updatedAtMs: now)
    }

    /// Only public profile IDs cross the resolver boundary, in catalog order.
    func resolveChatModel(defaultValueJSON: String?, candidates: [String]) throws -> (profileID: String, automatic: Bool)? {
        struct Resolve: Encodable {
            let type = "resolve_chat_model"
            let intent = ["kind": "inherit"]
            let default_value_json: String?
            let candidates: [[String: String]]
        }
        struct Resolution: Decodable { let kind: String; let profile_id: String?; let origin: String? }
        let result: Resolution = try executeQuery(Resolve(default_value_json: defaultValueJSON,
                                                          candidates: candidates.map { ["profile_id": $0] }))
        switch result.kind {
        case "resolved":
            guard let id = result.profile_id, result.origin == "default" || result.origin == "automatic" else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            return (id, result.origin == "automatic")
        case "no_automatic_candidate": return nil
        case "unavailable", "invalid_configuration":
            throw IOSApplicationRuntimeError.rejected(String(localized: "chat.model.unavailable_notice"))
        default: throw IOSApplicationRuntimeError.invalidResponse
        }
    }

    @discardableResult
    func upsertModelProfileCAS(_ input: IOSCanonicalModelProfile, expectedRevision: UInt64,
                               requestID: String = UUID().uuidString.lowercased()) throws -> UInt64 {
        let receipt = try submitReceipt(AppleDomainEnvelope.model(AppleInputCommand(type: "upsert_profile", input: input)),
                                        expectedRevision: expectedRevision, requestID: requestID)
        guard let revision = receipt["committed_revision"] as? NSNumber,
              let committedRevision = UInt64(revision.stringValue), committedRevision > 0 else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return committedRevision
    }

    func configureModelParameters(_ input: IOSCanonicalModelProfile, expectedRevision: UInt64,
                                  requestID: String = UUID().uuidString.lowercased()) throws -> UInt64 {
        let receipt = try submitReceipt(AppleDomainEnvelope.model(AppleInputCommand(type: "configure_parameters", input: input)),
                                        expectedRevision: expectedRevision, requestID: requestID)
        guard let revision = receipt["committed_revision"] as? NSNumber else { throw IOSApplicationRuntimeError.invalidResponse }
        return revision.uint64Value
    }

    /// A fixed, pure Application query. It neither creates a command receipt nor stages a pending mutation file.
    func admitHostOutput(routes: [AgentCoreJSONValue], preference: AgentCoreJSONValue) throws -> AgentCoreJSONValue {
        #if canImport(NolaCore)
        struct Arguments: Encodable { let routes: [AgentCoreJSONValue]; let preference: AgentCoreJSONValue }
        let arguments = try Self.encodeToFoundation(Arguments(routes: routes, preference: preference))
        let requestID = UUID().uuidString.lowercased()
        let input: [String: Any] = [
            "protocol_version": nola_core_application_service_protocol_version(),
            "client_id": "ios-application", "request_id": requestID,
            "command": ["type": "admit_host_output", "arguments": arguments],
        ]
        lock.lock(); defer { lock.unlock() }
        let receipt = try transmitEnvelope(input)
        switch receipt["status"] as? String {
        case "committed":
            guard let result = receipt["result"] else { throw IOSApplicationRuntimeError.invalidResponse }
            return try AgentCoreJSONValue(foundationValue: result)
        case "rejected":
            throw IOSApplicationRuntimeError.rejected((receipt["error"] as? [String: Any])?["message"] as? String ?? "Output admission rejected")
        default:
            throw IOSApplicationRuntimeError.outcomePending(requestID)
        }
        #else
        throw IOSApplicationRuntimeError.applicationUnavailable
        #endif
    }

    // MARK: - Transport & Receipt Submission

    private func submitReceipt<Command: Encodable>(_ command: Command, expectedRevision: UInt64? = nil, requestID: String) throws -> [String: Any] {
        #if canImport(NolaCore)
        let payload: Any = try (command as? AgentCoreJSONValue).map { try $0.foundationValue() } ?? Self.encodeToFoundation(command)
        guard var arguments = payload as? [String: Any],
              let type = arguments.removeValue(forKey: "type") as? String else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        var envelopeInput: [String: Any] = [
            "protocol_version": nola_core_application_service_protocol_version(),
            "client_id": "ios-application", "request_id": requestID,
            "command": ["type": type, "arguments": arguments],
        ]
        if let expectedRevision { envelopeInput["expected_revision"] = expectedRevision }
        if expectedRevision == nil, Self.isReadOnlyCommand(type: type, arguments: arguments) {
            lock.lock(); defer { lock.unlock() }
            let receipt = try transmitEnvelope(envelopeInput)
            switch receipt["status"] as? String {
            case "committed": return receipt
            case "rejected": throw IOSApplicationRuntimeError.rejected((receipt["error"] as? [String: Any])?["message"] as? String ?? "Query rejected")
            default: throw IOSApplicationRuntimeError.outcomePending(requestID)
            }
        }
        // An unclear outcome may still have written, so report every submission.
        defer { NotificationCenter.default.post(name: AppleCoreChanges.didWrite, object: nil) }
        // Like a connection invitation, an ephemeral question must never
        // enter the replay journal or hold up an active chat's interactions.
        // This instance owns a stable handle for the duration of the call.
        // Core serializes mutations and validates the original request ID.
        let sideQuestion: Bool
        if type == "slash_command_execute" {
            let input = ["input", "command", "text"].compactMap {
                (arguments[$0] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            }.first { !$0.isEmpty }
            sideQuestion = input.flatMap { ComposerCommand.parse($0)?.command } == .btw
        } else { sideQuestion = type == "conversation_side_question" }
        if type == "relay_client_start" || sideQuestion {
            guard !requestID.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
            let receipt = try transmitEnvelope(envelopeInput)
            try validateUnknownEffectReceipt(receipt, envelope: envelopeInput)
            return try checkedMutationReceipt(receipt, requestID: requestID)
        }
        lock.lock(); defer { lock.unlock() }
        let journal = try pendingCommandJournal.beginTransaction()
        defer { journal.close() }
        var pending = try journal.load()
        let fingerprint = try commandFingerprint(envelopeInput)
        if let retained = pending[requestID], try commandFingerprint(retained) != fingerprint {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        var recoveringOriginal = false
        if let existing = try pending.first(where: { try commandFingerprint($0.value) == fingerprint }) {
            envelopeInput = existing.value
            recoveringOriginal = true
        } else {
            while let unresolved = try IOSPendingCommandOwner.blockingRequest(
                for: envelopeInput, pending: pending, resolve: resolvePendingOwner) {
                guard let prior = pending[unresolved],
                      (prior["command"] as? [String: Any])?["type"] as? String == "conversation_control_patch",
                      let receipt = try? Self.lookupApplicationReceipt(prior, transmit: transmitEnvelope),
                      receipt["status"] as? String == "committed" else {
                    throw IOSApplicationRuntimeError.outcomePending(unresolved)
                }
                pending.removeValue(forKey: unresolved)
            }
        }
        guard let activeID = envelopeInput["request_id"] as? String, !activeID.isEmpty else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        pending[activeID] = envelopeInput
        try journal.save(pending)
        let receipt = recoveringOriginal ? try recoverEnvelope(envelopeInput) : try transmitEnvelope(envelopeInput)
        try validateUnknownEffectReceipt(receipt, envelope: envelopeInput)
        if ["committed", "conflict", "rejected"].contains(receipt["status"] as? String ?? "") {
            pending.removeValue(forKey: activeID)
            try journal.save(pending)
        }
        return try checkedMutationReceipt(receipt, requestID: activeID)
        #else
        throw IOSApplicationRuntimeError.applicationUnavailable
        #endif
    }

    private func checkedMutationReceipt(_ receipt: [String: Any], requestID: String) throws -> [String: Any] {
        switch receipt["status"] as? String {
        case "committed": return receipt
        case "accepted": throw IOSApplicationRuntimeError.outcomePending(requestID)
        case "conflict":
            guard let conflict = receipt["conflict"] as? [String: Any],
                  let scope = conflict["scope_id"] as? String,
                  let expected = conflict["expected_revision"] as? NSNumber,
                  let actual = conflict["actual_revision"] as? NSNumber else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            throw IOSApplicationRuntimeError.revisionConflict(scope: scope, expected: expected.uint64Value, actual: actual.uint64Value)
        case "rejected":
            guard let failure = AppleApplicationErrorReceipt.validated(receipt["error"]) else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            if failure.code == IOSStaleQueuedMessage.code { throw IOSStaleQueuedMessage() }
            throw IOSApplicationRuntimeError.rejected(failure.message)
        default:
            throw IOSApplicationRuntimeError.invalidResponse
        }
    }

    private func commandFingerprint(_ envelope: [String: Any]) throws -> Data {
        var identity = envelope; identity.removeValue(forKey: "request_id")
        return try JSONSerialization.data(withJSONObject: identity, options: [.sortedKeys])
    }

    private func resolvePendingOwner(_ owner: IOSPendingCommandOwner) throws -> IOSPendingCommandOwner {
        guard case .run(let runID) = owner else { return owner }
        let receipt = try transmitEnvelope(["protocol_version": Self.expectedServiceProtocol,
            "client_id": "ios-application", "request_id": UUID().uuidString.lowercased(),
            "command": ["type": "load_run_identity", "arguments": ["run_id": runID]]])
        guard receipt["status"] as? String == "committed", let result = receipt["result"] as? [String: Any],
              result["run_id"] as? String == runID, let context = result["conversation_id"] as? String,
              !context.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        return .conversation(context)
    }

    @discardableResult
    func recoverPendingCommands() throws -> [[String: Any]] {
        lock.lock(); defer { lock.unlock() }
        let journal = try pendingCommandJournal.beginTransaction(); defer { journal.close() }
        var pending = try journal.load()
        var receipts: [[String: Any]] = []
        for id in pending.keys.sorted() {
            guard let envelope = pending[id] else { continue }
            if envelope["expected_revision"] == nil,
               let command = envelope["command"] as? [String: Any],
               let type = command["type"] as? String, let arguments = command["arguments"] as? [String: Any],
               Self.isReadOnlyCommand(type: type, arguments: arguments) {
                pending.removeValue(forKey: id); try journal.save(pending); continue
            }
            let receipt: [String: Any]
            do {
                if try Self.unknownEffectIntent(envelope) != nil { continue }
                receipt = try recoverEnvelope(envelope)
                try validateUnknownEffectReceipt(receipt, envelope: envelope)
            } catch { continue }
            receipts.append(receipt)
            if ["committed", "conflict", "rejected"].contains(receipt["status"] as? String ?? "") {
                pending.removeValue(forKey: id); try journal.save(pending)
            }
        }
        return receipts
    }

    // MARK: - Unknown Effect & Owned Task Recovery

    func inspectUnknownEffectRecovery(conversationID: String, runID: String,
                                      assistantMessageID: String) throws -> IOSUnknownEffectRecoveryInspection? {
        guard [conversationID, runID, assistantMessageID].allSatisfy(IOSUnknownEffectRecoveryDecision.validID) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let result: IOSUnknownEffectRecoveryInspection? = try executeOptional(AgentCoreJSONValue.object([
            "type": .string("inspect_unknown_effect_recovery"), "conversation_id": .string(conversationID),
            "expected_run_id": .string(runID), "assistant_message_id": .string(assistantMessageID),
        ]))
        if let result {
            guard result.conversation_id == conversationID, result.run_id == runID,
                  result.assistant_message_id == assistantMessageID, result.targets.count <= 256 else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
        }
        return result
    }

    func resolveUnknownEffectRecovery(_ decision: IOSUnknownEffectRecoveryDecision,
                                      requestID: String) throws -> IOSUnknownEffectRecoveryReply {
        try decision.validate()
        guard IOSUnknownEffectRecoveryDecision.validID(requestID) else { throw IOSApplicationRuntimeError.invalidResponse }
        let reply: IOSUnknownEffectRecoveryReply = try executeMutation(
            AppleInputCommand(type: "resolve_unknown_effect_recovery", input: decision), requestID: requestID)
        try reply.validate(for: decision)
        return reply
    }

    func inspectOwnedTaskRecovery(_ owner: AppleOwnedTaskRecoveryOwner) throws -> IOSUnknownEffectRecoveryInspection? {
        struct Query: Encodable { let type = "inspect_owned_task_recovery"; let owner: AppleOwnedTaskRecoveryOwner }
        return try executeOptional(Query(owner: owner))
    }

    func resolveOwnedTaskRecovery(_ owner: AppleOwnedTaskRecoveryOwner,
                                  decision: IOSUnknownEffectRecoveryDecision) throws -> IOSUnknownEffectRecoveryReply {
        try decision.validate()
        guard decision.choice.kind == .keepUnknownBlocked else { throw IOSApplicationRuntimeError.invalidResponse }
        struct Command: Encodable { let type = "resolve_owned_task_recovery"; let owner: AppleOwnedTaskRecoveryOwner; let input: IOSUnknownEffectRecoveryDecision }
        let reply: IOSUnknownEffectRecoveryReply = try executeMutation(Command(owner: owner, input: decision), requestID: decision.resolution_id)
        try reply.validate(for: decision)
        return reply
    }

    func pendingOwnedTaskRecovery(_ owner: AppleOwnedTaskRecoveryOwner) throws -> IOSPendingUnknownEffectRecovery? {
        lock.lock(); defer { lock.unlock() }
        let journal = try pendingCommandJournal.beginTransaction(); defer { journal.close() }
        return try journal.load().values.compactMap { envelope in
            guard let command = envelope["command"] as? [String: Any],
                  command["type"] as? String == "resolve_owned_task_recovery",
                  let rawOwner = (command["arguments"] as? [String: Any])?["owner"],
                  try Self.decodeFoundation(AppleOwnedTaskRecoveryOwner.self, from: rawOwner) == owner else { return nil }
            return try Self.unknownEffectIntent(envelope)
        }.first
    }

    func pendingUnknownEffectRecovery(conversationID: String) throws -> IOSPendingUnknownEffectRecovery? {
        lock.lock(); defer { lock.unlock() }
        let journal = try pendingCommandJournal.beginTransaction(); defer { journal.close() }
        let matches = try journal.load().values
            .filter { try IOSPendingCommandOwner.decode($0) == .conversation(conversationID) }
            .compactMap(Self.unknownEffectIntent)
            .filter { $0.decision.conversation_id == conversationID }
        guard matches.count <= 1 else { throw IOSApplicationRuntimeError.invalidResponse }
        return matches.first
    }

    func recoverPendingUnknownEffectRecovery(_ expected: IOSPendingUnknownEffectRecovery) throws -> IOSUnknownEffectRecoveryReply {
        lock.lock(); defer { lock.unlock() }
        let journal = try pendingCommandJournal.beginTransaction(); defer { journal.close() }
        var pending = try journal.load()
        guard let envelope = pending[expected.requestID],
              try Self.unknownEffectIntent(envelope) == expected else { throw IOSApplicationRuntimeError.invalidResponse }
        let receipt = try recoverEnvelope(envelope)
        try validateUnknownEffectReceipt(receipt, envelope: envelope)
        guard receipt["status"] as? String == "committed", let result = receipt["result"] else {
            if ["conflict", "rejected"].contains(receipt["status"] as? String ?? "") {
                pending.removeValue(forKey: expected.requestID); try journal.save(pending)
                throw IOSApplicationRuntimeError.rejected("Recovery command rejected; inspect the exact Run again")
            }
            throw IOSApplicationRuntimeError.outcomePending(expected.requestID)
        }
        let reply = try Self.decodeFoundation(IOSUnknownEffectRecoveryReply.self, from: result)
        pending.removeValue(forKey: expected.requestID); try journal.save(pending)
        return reply
    }

    static func unknownEffectIntent(_ envelope: [String: Any]) throws -> IOSPendingUnknownEffectRecovery? {
        guard let command = envelope["command"] as? [String: Any],
              ["resolve_unknown_effect_recovery", "resolve_owned_task_recovery"].contains(command["type"] as? String ?? "") else { return nil }
        guard let requestID = envelope["request_id"] as? String,
              IOSUnknownEffectRecoveryDecision.validID(requestID),
              envelope["client_id"] as? String == "ios-application",
              (envelope["protocol_version"] as? NSNumber)?.isEqual(to: NSNumber(value: Self.expectedServiceProtocol)) == true,
              let input = (command["arguments"] as? [String: Any])?["input"] else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let decision = try decodeFoundation(IOSUnknownEffectRecoveryDecision.self, from: input)
        try decision.validate()
        return .init(requestID: requestID, decision: decision)
    }

    private func validateUnknownEffectReceipt(_ receipt: [String: Any], envelope: [String: Any]) throws {
        guard let intent = try Self.unknownEffectIntent(envelope), receipt["status"] as? String == "committed" else { return }
        guard let result = receipt["result"] else { throw IOSApplicationRuntimeError.invalidResponse }
        try Self.decodeFoundation(IOSUnknownEffectRecoveryReply.self, from: result).validate(for: intent.decision)
    }

    private func recoverEnvelope(_ input: [String: Any]) throws -> [String: Any] {
        try Self.recoverApplicationEnvelope(input, transmit: transmitEnvelope)
    }

    static func recoverApplicationEnvelope(_ input: [String: Any],
        transmit: ([String: Any]) throws -> [String: Any]) throws -> [String: Any] {
        if let receipt = try lookupApplicationReceipt(input, transmit: transmit) { return receipt }
        let replay = try transmit(input)
        try Self.validateApplicationReceipt(replay, input: input)
        return replay
    }

    private static func lookupApplicationReceipt(_ input: [String: Any],
        transmit: ([String: Any]) throws -> [String: Any]) throws -> [String: Any]? {
        guard let requestID = input["request_id"] as? String else { throw IOSApplicationRuntimeError.invalidResponse }
        let query: [String: Any] = ["protocol_version": Self.expectedServiceProtocol,
            "client_id": "ios-application", "request_id": UUID().uuidString.lowercased(),
            "command": ["type": "command_receipt", "arguments": ["request_id": requestID]]]
        let lookup = try transmit(query)
        try Self.validateApplicationReceipt(lookup, input: query)
        guard lookup["status"] as? String == "committed", let result = lookup["result"] else {
            throw IOSApplicationRuntimeError.outcomePending(requestID)
        }
        if result is NSNull { return nil }
        guard let receipt = result as? [String: Any] else { throw IOSApplicationRuntimeError.outcomePending(requestID) }
        try Self.validateApplicationReceipt(receipt, input: input)
        return receipt
    }

    private func transmitEnvelope(_ input: [String: Any]) throws -> [String: Any] {
        #if canImport(NolaCore)
        let requestID = input["request_id"] as? String ?? ""
        guard let handle else { throw IOSApplicationRuntimeError.applicationUnavailable }
        let data = try JSONSerialization.data(withJSONObject: input, options: [.sortedKeys])
        let pointer = data.withUnsafeBytes { nola_core_application_submit(handle, $0.bindMemory(to: UInt8.self).baseAddress, $0.count) }
        guard let pointer else { throw IOSApplicationRuntimeError.outcomePending(requestID) }
        defer { nola_core_free_c_string(pointer) }
        let response = Data(String(cString: pointer).utf8)
        do { return try Self.decodeApplicationResponse(response, input: input) }
        catch {
            NSLog("[IOSApplicationReceipt] %@", Self.receiptFailureDiagnostic(response, input: input))
            throw error
        }
        #else
        throw IOSApplicationRuntimeError.applicationUnavailable
        #endif
    }

    // MARK: - Expert Host Operations

    func expertHostOperation<Result: Decodable>(_ operation: AppleExpertHostOperation<AgentCoreJSONValue>) throws -> Result {
        guard let original = try Self.encodeToFoundation(operation) as? [String: Any] else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return try executeExpertHostOperation(original, isReadOnly: operation.isReadOnly)
    }

    private func loadPendingExpertOperations() throws -> [String: [String: Any]] {
        let transaction = try expertHostJournal.beginTransaction()
        defer { transaction.close() }
        let pending = try transaction.load()
        for (id, envelope) in pending {
            guard envelope["request_id"] as? String == id, envelope["client_id"] as? String == "native-expert-host",
                  (envelope["protocol_version"] as? NSNumber)?.isEqual(to: NSNumber(value: Self.expectedServiceProtocol)) == true else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
        }
        return pending
    }

    func reconcilePendingExpertAdmission(_ input: AppleAdmitExpertConversationMessage) throws -> AppleExpertMessageManifest<AgentCoreJSONValue>? {
        let expectedInput = try Self.encodeToFoundation(input)
        let currentAuthority = try Self.encodeToFoundation(AppleExpertTemplateAuthority.local())
        for envelope in try loadPendingExpertOperations().values {
            let operation = try AppleExpertHostIntentScope.operation(in: envelope)
            guard operation["kind"] as? String == "admit", let saved = operation["input"] as? [String: Any],
                  NSDictionary(dictionary: saved).isEqual(expectedInput),
                  NSDictionary(dictionary: try AppleExpertHostIntentScope.authority(operation)).isEqual(currentAuthority) else { continue }
            return try executeExpertHostOperation(operation, isReadOnly: false)
        }
        return nil
    }

    func reconcilePendingExpertPeerAdmission(_ input: AppleExpertPeerInput, authority: AppleExpertTemplateAuthority) throws -> AppleExpertPeerMaterial<AgentCoreJSONValue>? {
        let expectedAuthority = try Self.encodeToFoundation(authority)
        for envelope in try loadPendingExpertOperations().values {
            let operation = try AppleExpertHostIntentScope.operation(in: envelope)
            guard operation["kind"] as? String == "admit_peer",
                  try Self.decodeFoundation(AppleExpertPeerInput.self, from: operation["input"] ?? NSNull()) == input,
                  NSDictionary(dictionary: try AppleExpertHostIntentScope.authority(operation)).isEqual(expectedAuthority) else { continue }
            return try executeExpertHostOperation(operation, isReadOnly: false)
        }
        return nil
    }

    private func executeExpertHostOperation<Result: Decodable>(_ original: [String: Any], isReadOnly: Bool) throws -> Result {
        #if canImport(NolaCore)
        lock.lock(); defer { lock.unlock() }
        guard let handle else { throw IOSApplicationRuntimeError.applicationUnavailable }
        let transaction = isReadOnly ? nil : try expertHostJournal.beginTransaction()
        defer { transaction?.close() }
        var pending = try transaction?.load() ?? [:]
        var requestID = UUID().uuidString.lowercased()
        var actual = original
        let authority = try AppleExpertHostIntentScope.authority(original)
        guard NSDictionary(dictionary: authority).isEqual(try Self.encodeToFoundation(AppleExpertTemplateAuthority.local())) else {
            throw IOSApplicationRuntimeError.rejected("Expert template actor changed")
        }
        if !isReadOnly {
            let expected = try AppleExpertHostIntentScope.stableIdentity(original)
            for (id, envelope) in pending {
                guard envelope["request_id"] as? String == id, envelope["client_id"] as? String == "native-expert-host",
                      (envelope["protocol_version"] as? NSNumber)?.isEqual(to: NSNumber(value: Self.expectedServiceProtocol)) == true else {
                    throw IOSApplicationRuntimeError.invalidResponse
                }
                let retained = try AppleExpertHostIntentScope.operation(in: envelope)
                if try AppleExpertHostIntentScope.stableIdentity(retained) == expected { requestID = id; actual = retained }
                else if AppleExpertHostIntentScope.intersects(original, retained) { throw IOSApplicationRuntimeError.outcomePending(id) }
            }
            pending[requestID] = ["request_id": requestID, "client_id": "native-expert-host",
                "protocol_version": Self.expectedServiceProtocol,
                "command": ["type": "host_expert_template_operation", "arguments": ["operation": actual]]]
            try transaction?.save(pending)
        }
        var confirmed = false
        do {
            let bytes = try JSONSerialization.data(withJSONObject: ["request_id": requestID, "operation": actual], options: [.sortedKeys])
            let pointer = bytes.withUnsafeBytes { nola_core_application_expert_host_operation(handle, $0.bindMemory(to: UInt8.self).baseAddress, $0.count) }
            guard let pointer else { throw IOSApplicationRuntimeError.outcomePending(requestID) }
            defer { nola_core_free_c_string(pointer) }
            guard let reply = try JSONSerialization.jsonObject(with: Data(String(cString: pointer).utf8)) as? [String: Any],
                  let ok = reply["ok"] as? Bool else { throw IOSApplicationRuntimeError.invalidResponse }
            let failure = reply["error"] as? [String: Any]
            guard (reply["request_id"] as? String ?? failure?["request_id"] as? String) == requestID else {
                throw IOSApplicationRuntimeError.outcomePending(requestID)
            }
            if !ok, failure?["outcome_pending"] as? Bool != false { throw IOSApplicationRuntimeError.outcomePending(requestID) }
            let decoded: Result? = ok ? try Self.decodeFoundation(Result.self, from: reply["result"] ?? NSNull()) : nil
            if ok, let expertHostAcknowledgementObserver {
                try expertHostAcknowledgementObserver(
                    JSONSerialization.data(withJSONObject: actual, options: [.sortedKeys]),
                    JSONSerialization.data(withJSONObject: reply, options: [.sortedKeys]))
            }
            if ok, !isReadOnly {
                let resultData = try JSONSerialization.data(withJSONObject: reply["result"] ?? NSNull())
                switch actual["kind"] as? String {
                case "admit":
                    guard let input = actual["input"] else { throw IOSApplicationRuntimeError.invalidResponse }
                    let expected = try Self.decodeFoundation(AppleAdmitExpertConversationMessage.self, from: input)
                    let manifest = try AppleJSONCodec.decoder.decode(AppleExpertMessageManifest<AgentCoreJSONValue>.self, from: resultData)
                    guard manifest.version == 1, manifest.input == expected,
                          manifest.entries.map(\.participant) == expected.selected_participants,
                          Set(manifest.entries.map(\.child_submission_id)).count == manifest.entries.count else {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
                case "prepare_edited_resend":
                    guard let input = actual["input"] else { throw IOSApplicationRuntimeError.invalidResponse }
                    let expected = try Self.decodeFoundation(ApplePrepareEditedResend.self, from: input)
                    let prepared = try AppleJSONCodec.decoder.decode(ApplePreparedExpertResend<AgentCoreJSONValue>.self, from: resultData)
                    guard prepared.input == expected, !prepared.entries.isEmpty,
                          Set(prepared.entries.map { $0.prepared.run_id }).count == prepared.entries.count else {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
                default: try IOSExpertHostMutationValidation.validate(resultData, operation: actual)
                }
            }
            if transaction != nil { pending.removeValue(forKey: requestID); try transaction?.save(pending) }
            confirmed = true
            guard ok else {
                switch failure?["code"] as? String {
                case "expert_worker_unavailable": throw IOSApplicationRuntimeError.rejected(String(localized: "expert.host.expert_worker_unavailable"))
                case "configuration_unavailable": throw IOSApplicationRuntimeError.rejected(String(localized: "expert.host.configuration_unavailable"))
                default: throw IOSApplicationRuntimeError.rejected(failure?["message"] as? String ?? "Expert template authorization failed")
                }
            }
            guard let decoded else { throw IOSApplicationRuntimeError.invalidResponse }
            return decoded
        } catch {
            if !isReadOnly && !confirmed { throw IOSApplicationRuntimeError.outcomePending(requestID) }
            throw error
        }
        #else
        throw IOSApplicationRuntimeError.applicationUnavailable
        #endif
    }

    func attestEditedResendHostPolicy(conversationID: String, coreConfig: AgentCoreJSONValue, submission: AgentCoreJSONValue) throws -> AgentCoreJSONValue {
        #if canImport(NolaCore)
        let target = Data(conversationID.utf8)
        let config = try AppleJSONCodec.encoder.encode(AgentCoreJSONValue.object(["core_config": coreConfig, "submission": submission]))
        lock.lock(); defer { lock.unlock() }
        guard let handle else { throw IOSApplicationRuntimeError.applicationUnavailable }
        let pointer = target.withUnsafeBytes { tb in
            config.withUnsafeBytes { cb in
                nola_core_application_attest_resend_host_policy(handle, tb.bindMemory(to: UInt8.self).baseAddress, tb.count, cb.bindMemory(to: UInt8.self).baseAddress, cb.count)
            }
        }
        guard let pointer else { throw IOSApplicationRuntimeError.invalidResponse }
        defer { nola_core_free_c_string(pointer) }
        struct Reply: Decodable { let ok: Bool; let result: AgentCoreJSONValue? }
        let reply = try AppleJSONCodec.decoder.decode(Reply.self, from: Data(String(cString: pointer).utf8))
        guard reply.ok, let result = reply.result else {
            throw IOSApplicationRuntimeError.rejected("The fresh resend Host configuration could not be verified")
        }
        return result
        #else
        throw IOSApplicationRuntimeError.applicationUnavailable
        #endif
    }

    // MARK: - Data Sources, Memory, Automations, Skills & MCP

    func appendDataSourceUsage(_ input: IOSCanonicalDataSourceUsage) throws {
        _ = try executeBoolMutation(AppleDomainEnvelope.dataSource(AppleInputCommand(type: "record_usage", input: input)))
    }

    func listDataSourceUsage(limit: Int = 200) throws -> [IOSCanonicalDataSourceUsage] {
        try executeList(AppleDomainEnvelope.dataSource(AppleLimitCommand(type: "list_usage", limit: limit)), wrapperKeys: ["usage", "items", "records"])
    }

    func recallProfileMemories(query: String, limit: Int) throws -> [IOSCanonicalMemoryRecord] {
        try executeList(AppleDomainEnvelope.memory(AppleInputCommand(type: "recall", input: AppleDynamicRPCCommand(["query": query, "limit": limit]))),
                        wrapperKeys: ["memories", "items", "records"])
    }

    func upsertMemory(_ input: IOSCanonicalMemoryCandidate) throws -> IOSCanonicalMemoryRecord {
        try executeMutation(AppleDomainEnvelope.memory(AppleDynamicRPCCommand(type: "commit", ["input": input, "intent": "explicit_user"])))
    }

    func listMemories(limit: Int = Int.max) throws -> [IOSCanonicalMemoryRecord] {
        try executeList(AppleDomainEnvelope.memory(AppleLimitCommand(type: "list", limit: limit)), wrapperKeys: ["memories", "items", "records"])
    }

    func replaceMemories(expected: [IOSCanonicalMemoryRecord], candidates: [IOSCanonicalMemoryCandidate], deletedAtMs: Int64) throws -> [IOSCanonicalMemoryRecord] {
        try executeMutation(AppleDomainEnvelope.memory(AppleDynamicRPCCommand(type: "replace", [
            "intent": "explicit_user", "expected": expected, "candidates": candidates, "deleted_at_ms": deletedAtMs
        ])))
    }

    func upsertAutomationDefinition(_ input: IOSCanonicalAutomationDefinition) throws -> IOSCanonicalAutomationDefinition {
        try executeMutation(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: AppleInputCommand(type: "upsert", input: input))))
    }

    func listAutomationDefinitions() throws -> [IOSCanonicalAutomationDefinition] {
        let rows: [AutomationRow] = try executeList(
            AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: AppleTypedCommand(type: "list"))),
            wrapperKeys: ["automations", "definitions", "items", "records"]
        )
        return rows.compactMap(\.definition)
    }

    // A restored library can hold automations of other clients, which have no iOS execution spec.
    private struct AutomationRow: Decodable {
        let definition: IOSCanonicalAutomationDefinition?
        private enum CodingKeys: String, CodingKey { case executionSpec = "execution_spec" }

        init(from decoder: Decoder) throws {
            let fields = try decoder.container(keyedBy: CodingKeys.self)
            definition = fields.contains(.executionSpec) ? try IOSCanonicalAutomationDefinition(from: decoder) : nil
        }
    }

    @discardableResult
    func deleteAutomationDefinition(id: String, deletedAtMs: Int64) throws -> Bool {
        try executeMutation(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: AppleDeleteCommand(type: "delete", id: id, deletedAtMs: deletedAtMs))))
    }

    func retryAutomationRun(id: String, leaseToken: String, nextRetryAtMs: Int64, errorJSON: String, updatedAtMs: Int64) throws -> Bool {
        try executeMutation(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: AppleDynamicRPCCommand(type: "retry", [
            "id": id, "lease_token": leaseToken, "next_retry_at_ms": nextRetryAtMs, "error_json": errorJSON, "updated_at_ms": updatedAtMs
        ]))))
    }

    func upsertSkill(_ input: AppleCanonicalSkill) throws -> AppleCanonicalSkill {
        let receipt = try submitReceipt(AppleDomainEnvelope.skill(AppleInputCommand(type: "upsert", input: input)), requestID: UUID().uuidString.lowercased())
        guard let result = receipt["result"] else { throw IOSApplicationRuntimeError.invalidResponse }
        let target = (result as? [String: Any]).flatMap { $0["skill"] ?? $0["record"] } ?? result
        return try Self.decodeFoundation(AppleCanonicalSkill.self, from: target)
    }

    func createUserSkill(_ input: AppleCanonicalSkill) throws -> AppleCanonicalSkillEditor {
        try executeMutation(AppleDomainEnvelope.skill(AppleInputCommand(type: "create_user", input: input)))
    }

    func configureUserSkill(_ input: AppleCanonicalSkill, expected: AppleCanonicalSkillEditor) throws -> AppleCanonicalSkillEditor {
        guard input.id == expected.record.id else { throw IOSApplicationRuntimeError.rejected("Skill editor identity cannot change") }
        return try executeMutation(AppleDomainEnvelope.skill(AppleSkillRevisionInputCommand(type: "configure_user", input: input, expectedRevision: expected.revision)))
    }

    func upsertMCPServer(_ input: IOSCanonicalMCPServer) throws -> IOSCanonicalMCPServer {
        try executeMutation(AppleDomainEnvelope.mcp(AppleInputCommand(type: "upsert", input: input)))
    }

    func createMCPServer(_ input: IOSCanonicalMCPServer) throws -> IOSCanonicalMCPServer {
        try executeMutation(AppleDomainEnvelope.mcp(AppleMCPWriteCommand(
            type: "create", id: input.id, displayName: input.displayName, enabled: input.enabled,
            configurationJSON: input.configurationJSON, expectedRevision: nil, createdAtMs: input.createdAtMs, updatedAtMs: nil)))
    }

    func configureMCPServer(_ input: IOSCanonicalMCPServer, expected: IOSCanonicalMCPServer) throws -> IOSCanonicalMCPServer {
        guard input.id == expected.id else { throw IOSApplicationRuntimeError.rejected("MCP editor identity cannot change") }
        return try executeMutation(AppleDomainEnvelope.mcp(AppleMCPWriteCommand(
            type: "configure", id: input.id, displayName: input.displayName, enabled: input.enabled,
            configurationJSON: input.configurationJSON, expectedRevision: expected.revision, createdAtMs: nil, updatedAtMs: input.updatedAtMs)))
    }

    // MARK: - Conversations, Projections & Context

    func createConversation(id: String, title: String, settingsJSON: String?, createdAtMs: Int64, updatedAtMs: Int64) throws {
        struct Receipt: Decodable { let created: Bool }
        let receipt: Receipt = try executeMutation(AppleInputCommand(
            type: "create_conversation",
            input: AppleDynamicRPCCommand(["id": id, "title": title, "settings_json": settingsJSON, "created_at_ms": createdAtMs, "updated_at_ms": updatedAtMs])))
        guard receipt.created else {
            throw IOSApplicationRuntimeError.rejected("Conversation already exists; its configuration was not changed.")
        }
    }

    func importConversationTranscript(importID: String, source: String, conversationID: String, expectedMessageCount: Int, messages: [IOSCanonicalConversationMessage], importedAtMs: Int64) throws {
        let _: AgentCoreJSONValue = try executeMutation(AppleInputCommand(
            type: "import_conversation_transcript",
            input: AppleDynamicRPCCommand(["import_id": importID, "source": source, "conversation_id": conversationID, "expected_message_count": expectedMessageCount, "messages": messages, "imported_at_ms": importedAtMs])))
    }

    func loadConversationHeader(id: String, includeSourceOverrides: Bool = false) throws -> IOSCanonicalConversation? {
        try executeOptional(AppleDynamicRPCCommand(type: "load_conversation", ["header_only": true, "conversation_id": id, "include_source_overrides": includeSourceOverrides]))
    }

    func loadConversationTail(id: String) throws -> IOSCanonicalConversation? {
        try executeOptional(AppleDynamicRPCCommand(type: "load_conversation", ["conversation_id": id, "limit": 1, "window_only": true]))
    }

    func loadConversation(id: String) throws -> IOSCanonicalConversation? {
        try executeOptional(AppleConversationIDCommand(type: "load_conversation", conversationID: id))
    }

    func loadConversationProjectionV1(id: String) throws -> IOSConversationProjectionV1 {
        try executeQuery(AppleConversationIDCommand(type: "load_conversation_projection_v1", conversationID: id))
    }

    func loadConversationProjectionWindowV1(id: String, beforeOrdinal: Int64?, limit: Int, contentByteLimit: Int) throws -> IOSConversationProjectionWindowV1 {
        try executeQuery(AppleDynamicRPCCommand(type: "load_conversation_projection_window_v1", [
            "conversation_id": id, "before_ordinal": beforeOrdinal, "limit": limit, "content_byte_limit": contentByteLimit, "window_only": true
        ]))
    }

    /// Read a consistent Core snapshot, newest window first. Each window is a
    /// separate, validated receipt. Never join pages across an append or rewind.
    func readConversationWindows(
        id: String, pageSize: Int = 128,
        visit: (IOSConversationProjectionWindowV1) throws -> Bool
    ) throws {
        var cursor: Int64?
        var sequence: UInt64?
        var expected: UInt64?
        var count: UInt64 = 0
        let owner = UUID(uuidString: id)
        while true {
            try Task.checkCancellation()
            let page = try loadConversationProjectionWindowV1(
                id: id, beforeOrdinal: cursor, limit: pageSize, contentByteLimit: Int.max
            )
            let actual = page.projection.conversationID
            let size = UInt64(page.projection.messages.count)
            guard actual == id || (owner != nil && UUID(uuidString: actual) == owner),
                  sequence == nil || sequence == page.eventSequence,
                  expected == nil || expected == page.totalMessageCount,
                  count <= page.totalMessageCount, size <= page.totalMessageCount - count else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            count += size
            sequence = page.eventSequence
            expected = page.totalMessageCount
            if page.hasMore {
                guard size > 0, count < page.totalMessageCount,
                      let next = page.beforeOrdinal, next > 0, next < (cursor ?? Int64.max) else {
                    throw IOSApplicationRuntimeError.invalidResponse
                }
                cursor = next
            } else if count != page.totalMessageCount {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            guard try visit(page), page.hasMore else { return }
        }
    }

    /// Core's one-line plain text for a conversation row.
    func conversationPreview(id: String) throws -> String {
        struct Reply: Decodable { let preview: String? }
        let reply: Reply = try executeCommand(AppleDynamicRPCCommand(type: "conversation_preview", ["conversation_id": id]))
        return reply.preview ?? ""
    }

    func listConversations() throws -> [IOSCanonicalConversationSummary] { try listConversationDirectory(commandType: "list_conversations") }
    func listRootConversations() throws -> [IOSCanonicalConversationSummary] { try listConversationDirectory(commandType: "list_root_conversations") }

    private func listConversationDirectory(commandType: String) throws -> [IOSCanonicalConversationSummary] {
        var result: [IOSCanonicalConversationSummary] = []
        while true {
            let query = AppleDynamicRPCCommand(["directory_only": true, "non_empty": false, "limit": 1024, "offset": result.count])
            let page: [IOSCanonicalConversationSummary] = try executeList(
                AppleDynamicRPCCommand(type: commandType, ["query": query]),
                wrapperKeys: ["conversations", "sessions", "items", "records"])
            result.append(contentsOf: page)
            if page.count < 1024 { return result }
        }
    }

    func refreshFirstMessageTitle(id: String) throws -> String? {
        struct Updated: Decodable { let title: String }
        let result: Updated? = try executeOptional(AppleDynamicRPCCommand(type: "rename_conversation", [
            "conversation_id": id, "title_source": "first_message", "updated_at_ms": Int64(Date().timeIntervalSince1970 * 1_000)
        ]))
        return result?.title
    }

    func renameConversation(id: String, title: String, updatedAtMs: Int64) throws {
        guard try executeBoolMutation(AppleDynamicRPCCommand(type: "rename_conversation", [
            "conversation_id": id, "title": title, "title_source": "user", "updated_at_ms": updatedAtMs
        ])) else { throw IOSApplicationRuntimeError.invalidResponse }
    }

    func prepareContextMaintenance(source: IOSContextCompactionSource, input: AgentCoreContextPrepareInput) throws -> IOSContextMaintenancePlan {
        try executeQuery(AppleDomainEnvelope.context(AppleDynamicRPCCommand(type: "prepare_maintenance", ["source": source, "input": input])))
    }

    func commitContextMaintenance(plan: IOSContextMaintenancePlan, validatedSource: IOSContextCompactionSource, currentInput: AgentCoreContextPrepareInput, summary: String) throws {
        let input = AppleDynamicRPCCommand([
            "source": plan.source, "validated_source": validatedSource, "original_input": plan.input,
            "current_input": currentInput, "summary": summary, "committed_at_ms": Int64(Date().timeIntervalSince1970 * 1000)
        ])
        let output: AgentCoreContextPrepareResponse = try executeMutation(AppleDomainEnvelope.context(AppleInputCommand(type: "commit_maintenance", input: input)))
        if output.action == "cannot_fit" { throw ContextOutboundPreparationError.cannotFit }
        guard output.action == "ready" else { throw ContextOutboundPreparationError.invalidCoreAction(output.action) }
    }

    func prepareContextCompaction(conversationID: String) throws -> IOSContextCompactionSource {
        try executeQuery(AppleDomainEnvelope.context(AppleDynamicRPCCommand(type: "prepare_compaction", ["conversation_id": conversationID])))
    }

    func replaceContextSummary(source: IOSContextCompactionSource, summary: String) throws {
        let _: Bool = try executeMutation(AppleDomainEnvelope.context(AppleDynamicRPCCommand(type: "replace_summary", [
            "source": source, "summary": summary, "committed_at_ms": Int64(Date().timeIntervalSince1970 * 1000)
        ])))
    }

    func patchConversationConfiguration(id: String, expectedRevision: Int64, patchJSON: String, updatedAtMs: Int64) throws -> IOSConfigurationCommitResult {
        try executeMutation(AppleInputCommand(type: "patch_conversation_configuration", input: AppleDynamicRPCCommand([
            "conversation_id": id, "expected_revision": expectedRevision, "patch_json": patchJSON, "updated_at_ms": updatedAtMs
        ])))
    }

    @discardableResult
    func deleteConversation(id: String) throws -> Bool {
        try executeBoolMutation(AppleConversationIDCommand(type: "delete_conversation", conversationID: id))
    }

    func readHistoricalPart(owner: IOSHistoricalPartRequest.Owner, revision: Int64) throws -> IOSConversationProjectionV1.HistoricalProjection? {
        try executeOptional(AppleDynamicRPCCommand(type: "read_historical_part", [
            "owner": owner, "expected_conversation_revision": revision, "maximum_output_bytes": 32768
        ]))
    }

    func readHistoricalOriginal(_ query: IOSHistoricalOriginalQuery) throws -> IOSHistoricalOriginalPage {
        let page: IOSHistoricalOriginalPage = try executeQuery(query)
        guard page.matches(query) else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "Historical content changed. Reopen its details."))
        }
        return page
    }

    func submitUIInteraction(_ input: AppleUISubmission<AgentCoreJSONValue>) throws -> AppleUIInteractionReceipt<AgentCoreJSONValue> {
        try executeMutation(AppleUISubmitCommand(input: input),
            requestID: "ui-interaction:\(input.interaction.identity.owner.conversation_id):\(input.submission_id)")
    }

    // MARK: - Child Pump, Mobile MCP & Agent Commands

    func startChildPump(_ input: AgentCoreJSONValue) throws -> AppleChildPump {
        #if canImport(NolaCore)
        let data = try AppleJSONCodec.encoder.encode(input)
        let transport: AppleChildPump = try {
            lock.lock(); defer { lock.unlock() }
            guard let handle else { throw IOSApplicationRuntimeError.applicationUnavailable }
            var error: UnsafeMutablePointer<CChar>?
            let pump = data.withUnsafeBytes { nola_core_child_pump_start(handle, $0.bindMemory(to: UInt8.self).baseAddress, $0.count, &error) }
            defer { if let error { nola_core_free_c_string(error) } }
            guard let pump else { throw IOSApplicationRuntimeError.rejected(error.map { String(cString: $0) } ?? "Child admission is unconfirmed") }
            return AppleChildPump(admittedHandle: pump)
        }()
        childPumpObserver?(transport)
        return transport
        #else
        throw IOSApplicationRuntimeError.applicationUnavailable
        #endif
    }

    func mobileMcpHost(_ command: AgentCoreJSONValue) throws -> AgentCoreJSONValue {
        #if canImport(NolaCore)
        let isCancellation = command.objectFields?["type"] == .string("cancel")
        lock.lock()
        let retained = isCancellation ? nil : handle.flatMap { nola_core_mobile_mcp_retain($0) }
        lock.unlock()
        guard isCancellation || retained != nil else { throw IOSApplicationRuntimeError.applicationUnavailable }
        defer { if let retained { nola_core_application_free(retained) } }
        let data = try AppleJSONCodec.encoder.encode(command)
        let response = data.withUnsafeBytes { nola_core_mobile_mcp_host(retained, $0.bindMemory(to: UInt8.self).baseAddress, $0.count) }
        guard let response else { throw IOSApplicationRuntimeError.invalidResponse }
        defer { nola_core_free_c_string(response) }
        let value = try AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: Data(String(cString: response).utf8))
        guard case .object(let fields) = value else { throw IOSApplicationRuntimeError.invalidResponse }
        guard fields["ok"] == .bool(true), let result = fields["result"] else {
            let detail = fields["error"]?.objectFields?["message"]?.stringScalar ?? "MCP Host rejected request"
            throw IOSApplicationRuntimeError.rejected(detail)
        }
        return result
        #else
        throw IOSApplicationRuntimeError.applicationUnavailable
        #endif
    }

    func executeAgentCommand(_ command: AgentCoreJSONValue) throws -> AgentCoreJSONValue {
        let receipt = try submitReceipt(command, requestID: Self.stableRequestID(command) ?? UUID().uuidString.lowercased())
        guard let result = receipt["result"] else { throw IOSApplicationRuntimeError.invalidResponse }
        return try AgentCoreJSONValue(foundationValue: result)
    }

    private static func stableRequestID(_ command: AgentCoreJSONValue) -> String? {
        guard let fields = command.objectFields else { return nil }
        let input = fields["input"]?.objectFields ?? [:]
        switch fields["type"]?.stringScalar {
        case "prepare_in_place_resend":
            return input["operation_id"]?.stringScalar.map { "in-place-resend:\($0)" }
        case "admit_conversation_user_message":
            guard let owner = input["conversation_id"]?.stringScalar, let message = input["message_id"]?.stringScalar else { return nil }
            return "expert-admission:\(owner):\(message)"
        case "begin_queued_user_turn":
            guard let id = input["command_id"]?.stringScalar, let attempt = input.iosInt64("delivery_attempt") else { return nil }
            return "queued-admission:\(id):\(attempt)"
        case "reduce_and_commit_active_submission":
            return input["transition_id"]?.stringScalar.map { "active-submission:\($0)" }
        case "step_goal":
            guard let operation = fields["control"]?.objectFields?["operation_id"]?.stringScalar,
                  let owner = fields["conversation_id"]?.stringScalar else { return nil }
            return "embedded-goal:\(owner):\(operation)"
        default: return nil
        }
    }

    struct AuxiliaryInvocationReceipt: Decodable {
        struct Operation: Decodable {
            let id: String; let revision: Int64; let state: String; let attemptsStarted: Int
            enum CodingKeys: String, CodingKey { case id, revision, state; case attemptsStarted = "attempts_started" }
        }
        struct Attempt: Decodable { let id: String; let revision: Int64; let state: String; let usage: AgentCoreJSONValue }
        let operation: Operation; let attempt: Attempt?; let dispatchPermitted: Bool
        enum CodingKeys: String, CodingKey { case operation, attempt; case dispatchPermitted = "dispatch_permitted" }
    }

    func executeAuxiliaryInvocation(_ command: [String: AgentCoreJSONValue]) throws -> AuxiliaryInvocationReceipt {
        try executeMutation(AgentCoreJSONValue.object(["type": .string("auxiliary_invocation"), "command": .object(command)]))
    }

    func conversationRuntimeSnapshot(conversationID: String) throws -> AppleConversationRuntimeSnapshot {
        try executeQuery(AppleDynamicRPCCommand(type: "conversation_runtime_snapshot", [
            "conversation_id": conversationID,
            "locale": Locale.preferredLanguages.first ?? "en",
        ]))
    }

    func patchConversationControlState(conversationID: String, patch: AppleConversationControlPatch) throws -> AppleConversationRuntimeSnapshot {
        try executeMutation(AppleDynamicRPCCommand(type: "conversation_control_patch", [
            "conversation_id": conversationID,
            "patch": patch,
            "locale": Locale.preferredLanguages.first ?? "en",
        ]))
    }

    func executeSlashCommand(conversationID: String?, input: String) throws -> CoreSlashCommandResult {
        let locale = ComposerCommand.locale
        return try executeMutation(AppleDynamicRPCCommand(type: "slash_command_execute", ["conversation_id": conversationID, "input": input, "locale": locale]))
    }

    func enqueueConversationMessage(conversationID: String, content: String, mode: String = "queue", expectedRunID: String? = nil) throws -> AppleConversationQueueResponse {
        try executeMutation(AppleDynamicRPCCommand(type: "conversation_queue_enqueue", ["conversation_id": conversationID, "content": content, "mode": mode, "expected_run_id": expectedRunID]))
    }

    func steerQueuedMessageNow(conversationID: String, itemID: String, expectedRunID: String? = nil) throws -> AppleConversationQueueResponse {
        try executeMutation(AppleDynamicRPCCommand(type: "conversation_queue_steer_now", ["conversation_id": conversationID, "item_id": itemID, "expected_run_id": expectedRunID]))
    }

    func removeQueuedMessage(conversationID: String, itemID: String) throws -> AppleConversationQueueResponse {
        try executeMutation(AppleDynamicRPCCommand(type: "conversation_queue_remove", ["conversation_id": conversationID, "item_id": itemID]))
    }

    func popNextQueuedMessage(conversationID: String) throws -> AppleConversationQueueResponse {
        try executeMutation(AppleDynamicRPCCommand(type: "conversation_queue_pop", ["conversation_id": conversationID]))
    }

    func chatgptPlanStatus() throws -> IOSChatGPTPlanStatus { try executeQuery(AppleTypedCommand(type: "chatgpt_plan_status")) }

    func chatgptPlanAction(_ action: String, attemptId: String? = nil) throws -> IOSChatGPTPlanStatus {
        try executeMutation(AppleDynamicRPCCommand(type: "chatgpt_plan_action", ["action": action, "body": AppleDynamicRPCCommand(["attemptId": attemptId])]))
    }

    // MARK: - AppleApplicationCommandExecutor Conformance

    func executeCommand<Command: Encodable, Result: Decodable>(_ command: Command) throws -> Result { try executeMutation(command) }
    func executeOptionalCommand<Command: Encodable, Result: Decodable>(_ command: Command) throws -> Result? { try executeOptional(command) }
    func executeListCommand<Command: Encodable, Element: Decodable>(_ command: Command, wrapperKeys: [String]) throws -> [Element] {
        try executeList(command, wrapperKeys: wrapperKeys)
    }
    func executeBoolCommand<Command: Encodable>(_ command: Command) throws -> Bool { try executeBoolMutation(command) }

    private func executeList<Command: Encodable, Element: Decodable>(_ command: Command, wrapperKeys: [String]) throws -> [Element] {
        let receipt = try submitReceipt(command, requestID: UUID().uuidString.lowercased())
        guard let result = receipt["result"],
              let decoded: [Element] = try AppleApplicationJSONCodec.decodeListObject(result, wrapperKeys: wrapperKeys) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return decoded
    }

    private func executeBoolMutation<Command: Encodable>(_ command: Command) throws -> Bool {
        let receipt = try submitReceipt(command, requestID: UUID().uuidString.lowercased())
        guard let result = receipt["result"], let value = AppleApplicationJSONCodec.decodeBoolObject(result) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return value
    }

    private func executeOptional<Command: Encodable, Result: Decodable>(_ command: Command) throws -> Result? {
        let receipt = try submitReceipt(command, requestID: UUID().uuidString.lowercased())
        guard let result = receipt["result"], !(result is NSNull) else { return nil }
        return try Self.decodeFoundation(Result.self, from: result)
    }

    func requestDataSourceRefresh(id: String, expectedRevision: Int64, reason: String, requestedAtMs: Int64) throws -> IOSCanonicalDataSource {
        try executeMutation(AppleDomainEnvelope.dataSource(AppleDynamicRPCCommand(type: "request_refresh", [
            "id": id, "expected_revision": expectedRevision, "reason": reason, "requested_at_ms": requestedAtMs
        ])))
    }

    func recordDataSourceRead(id: String, readToken: String, result: IOSCanonicalDataSourceReadResult, recordedAtMs: Int64) throws -> IOSCanonicalDataSource {
        try executeMutation(AppleDomainEnvelope.dataSource(AppleDynamicRPCCommand(type: "record_read", [
            "id": id, "read_token": readToken, "result": result, "recorded_at_ms": recordedAtMs
        ])))
    }

    nonisolated func resolveDataSources(conversationID: String, nowMs: Int64, disclosesToCloud: Bool = true) throws -> [IOSCanonicalDataSourceContextSelection] {
        try executeQuery(AppleDomainEnvelope.dataSource(AppleDynamicRPCCommand(type: "resolve_for_conversation", [
            "conversation_id": conversationID, "now_ms": nowMs, "discloses_to_cloud": disclosesToCloud
        ])))
    }

    @discardableResult
    nonisolated func setDataSourceOverride(conversationID: String, sourceID: String, value: IOSCanonicalDataSourceOverride, updatedAtMs: Int64) throws -> Bool {
        try executeMutation(AppleDomainEnvelope.dataSource(AppleDynamicRPCCommand(type: "set_conversation_override", [
            "conversation_id": conversationID, "source_id": sourceID, "value": value, "updated_at_ms": updatedAtMs
        ])))
    }

    nonisolated func dataSourceOverride(conversationID: String, sourceID: String) throws -> IOSCanonicalDataSourceOverride {
        try executeQuery(AppleDomainEnvelope.dataSource(AppleDynamicRPCCommand(type: "get_conversation_override", [
            "conversation_id": conversationID, "source_id": sourceID
        ])))
    }

    nonisolated func runCustomToolsCommand<Command: Encodable, Response: Decodable>(_ command: Command) throws -> Response {
        try executeMutation(command)
    }
}

// MARK: - Canonical Model Conversions

nonisolated extension UserUploadedContextItem {
    var canonicalSkill: AppleCanonicalSkill {
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        return AppleCanonicalSkill(
            id: id.uuidString.lowercased(), source: .user, version: version ?? "user",
            displayName: name, summary: description, category: "user",
            instructionsRef: "nola://ios/skills/\(id.uuidString.lowercased())", instructionsText: content,
            requiredTools: (requiredTools ?? []).map { .builtin(toolName: $0) },
            defaultMode: nil, enabled: enabled, createdAtMs: now, updatedAtMs: now, deletedAtMs: nil)
    }
}

nonisolated extension AppleCanonicalSkill {
    var uploadedContextItem: UserUploadedContextItem? {
        guard let uuid = UUID(uuidString: id) else { return nil }
        let tools = requiredTools.compactMap { if case .builtin(let name) = $0 { return name } else { return nil } }
        return UserUploadedContextItem(
            id: uuid, name: displayName, content: instructionsText, description: summary, enabled: enabled,
            version: version, requiredTools: tools.isEmpty ? nil : tools,
            packageReference: IOSGitHubSkillPackages.sourceURL(reference: instructionsRef) == nil ? nil : instructionsRef)
    }
}

nonisolated extension UserMCPServer {
    var canonicalMCPServer: IOSCanonicalMCPServer? {
        guard let data = try? AppleJSONCodec.encoder.encode(self),
              let configuration = String(data: data, encoding: .utf8) else { return nil }
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        return IOSCanonicalMCPServer(
            id: id.uuidString.lowercased(), displayName: name, enabled: enabled,
            configurationJSON: configuration, revision: 0, createdAtMs: now, updatedAtMs: now, deletedAtMs: nil)
    }
}

nonisolated extension IOSCanonicalMCPServer {
    var userMCPServer: UserMCPServer? {
        guard let canonicalID = UUID(uuidString: id), let data = configurationJSON.data(using: .utf8),
              var server = try? AppleJSONCodec.decoder.decode(UserMCPServer.self, from: data) else { return nil }
        server.id = canonicalID; server.name = displayName; server.enabled = enabled
        return server
    }
}

nonisolated extension ChatMemoryRecord {
    var canonicalRecord: IOSCanonicalMemoryCandidate? {
        let timestamp = Int64((observedAt ?? Date()).timeIntervalSince1970 * 1_000)
        return IOSCanonicalMemoryCandidate(
            record: IOSCanonicalSemanticMemoryRecord(
                id: id, owner: owner,
                namespace: IOSCanonicalMemoryNamespace(kind: "custom", name: namespace.rawValue),
                scope: "global", kind: kind == .semantic ? "reference" : "other",
                content: text, summary: nil, tags: [],
                confidence: confidence ?? 0.6, importance: confidence ?? 0.6, sensitivity: sensitivity,
                retention: IOSCanonicalMemoryRetention(mode: retention == .durable ? "permanent" : "session", expiresAt: nil),
                supersedes: supersedes,
                provenance: IOSCanonicalMemoryProvenance(
                    kind: "explicit_user", source: provenance.source,
                    sessionID: provenance.conversationID?.uuidString, turnID: provenance.messageID?.uuidString,
                    itemIDs: [provenance.sourceID, provenance.messageID?.uuidString].compactMap { $0 },
                    observedAt: observedAt.map { AppleJSONCodec.iso8601String(from: $0) })),
            quality: nil, proposedAtMs: timestamp)
    }
}

nonisolated extension IOSCanonicalMemoryRecord {
    var chatMemoryRecord: ChatMemoryRecord? {
        guard let namespace = profileSection.flatMap(ChatMemoryNamespace.init(rawValue:)) else { return nil }
        return ChatMemoryRecord(
            id: record.id, owner: record.owner, namespace: namespace,
            kind: record.kind == "reference" ? .semantic : .procedural,
            text: record.content, confidence: record.confidence,
            provenance: ChatMemoryProvenance(
                source: record.provenance.source, sourceID: record.provenance.itemIDs.first,
                conversationID: record.provenance.sessionID.flatMap(UUID.init(uuidString:)),
                messageID: record.provenance.turnID.flatMap(UUID.init(uuidString:))),
            observedAt: record.provenance.observedAt.flatMap(AppleJSONCodec.parseISO8601Date),
            retention: record.retention.mode == "permanent" ? .durable : .session,
            supersedes: record.supersedes, sensitivity: record.sensitivity)
    }
}

nonisolated private struct IOSURLDataSourceMetadata: Codable { let owner: String; let source: URLDataSource }

extension URLDataSource {
    var canonicalSubmission: IOSCanonicalDataSourceSubmission? {
        guard let metadataData = try? AppleJSONCodec.iso8601Encoder.encode(IOSURLDataSourceMetadata(owner: "ios.url_fetcher", source: self)),
              let metadataJSON = String(data: metadataData, encoding: .utf8) else { return nil }
        let (canonicalKind, locationKind): (IOSCanonicalDataSourceKind, IOSCanonicalDataSourceLocationKind) = switch kind {
        case .file, .localReminder: (.localFile, .localPath)
        case .folder: (.directory, .localPath)
        case .sqlite: (.sqlite, .databaseReference)
        case .git: (.git, .localPath)
        case .imap: (.imap, .opaqueReference)
        case .rss: (.rss, .httpURL)
        case .system: (.platform, .platformResource)
        case .website, .webSearch, .api, .feed, .calendarFeed: (.http, .httpURL)
        case .custom: (.custom, .opaqueReference)
        }
        var parameters: [String: AgentCoreDataSourceJSON] = ["metadataJSON": .string(metadataJSON)]
        var secretReferences: [String] = []
        if kind == .imap {
            let trimmedUsername = (imapUsername ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedUsername.isEmpty { parameters["username"] = .string(trimmedUsername) }
            let trimmedMailbox = (imapMailbox ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            parameters["mailbox"] = .string(trimmedMailbox.isEmpty ? "INBOX" : trimmedMailbox)
            secretReferences = ["datasource:\(imapAccount)"]
        }
        let timestamp = Int64(updatedAt.timeIntervalSince1970 * 1_000)
        return IOSCanonicalDataSourceSubmission(
            draft: IOSCanonicalDataSourceDraft(
                id: id.uuidString, name: name, kind: canonicalKind,
                configuration: IOSCanonicalDataSourceConfiguration(
                    connectorID: validationContract?.connectorID ?? (kind == .imap ? "imap" : "ios.url-fetcher"),
                    locationKind: locationKind, location: url, parameters: parameters, secretReferences: secretReferences),
                accessPolicy: accessPolicy.rawValue,
                authorization: IOSCanonicalDataSourceAuthorization(
                    state: locationKind == .httpURL ? .notRequired : (validationContract == nil ? .notDetermined : .authorized),
                    capability: locationKind == .httpURL ? nil : id.uuidString, observedAtMs: timestamp),
                freshnessPolicy: IOSCanonicalDataSourceFreshnessPolicy(
                    maximumAgeMinutes: UInt64(max(1, validationContract?.maximumAgeMinutes ?? 60)), allowStaleFallback: false),
                capabilities: ["read", "context"], privacy: "local-first", createdAtMs: timestamp, updatedAtMs: timestamp),
            validationContract: validationContract?.coreContractJSON, enabled: enabled)
    }
}

private nonisolated struct IOSCanonicalValidationProjection: Decodable {
    struct Recipe: Decodable { let method, operationId: String; let configurationKeys: [String]; let outputSchema: AgentCoreDataSourceJSON }
    let sourceId: UUID; let connectorId: String; let connectorVersion: Int; let readerDescription: String
    let readRecipe: Recipe; let schemaFields: [String]; let redactedSample: String
    let recordCount, maximumAgeMinutes: Int; let validationState: URLDataSourceValidationState
    let validatedAt: Date; let observedAt: Date?

    static func decode(_ contract: [String: AgentCoreDataSourceJSON]) throws -> URLDataSourceValidationContract {
        let wire = try AppleJSONCodec.flexibleISO8601Decoder.decode(Self.self, from: AppleJSONCodec.encoder.encode(contract))
        guard let method = URLDataSourceReadMethod(rawValue: wire.readRecipe.method == "platformApi" ? "platformAPI" : wire.readRecipe.method) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let schema = try AppleJSONCodec.sortedKeysEncoder.encode(wire.readRecipe.outputSchema)
        return URLDataSourceValidationContract(
            sourceID: wire.sourceId, connectorID: wire.connectorId, connectorVersion: wire.connectorVersion,
            readerDescription: wire.readerDescription,
            readRecipe: URLDataSourceReadRecipe(method: method, operationID: wire.readRecipe.operationId,
                configurationKeys: wire.readRecipe.configurationKeys, outputSchemaJSON: String(decoding: schema, as: UTF8.self)),
            schemaFields: wire.schemaFields, redactedSample: wire.redactedSample, recordCount: wire.recordCount,
            maximumAgeMinutes: wire.maximumAgeMinutes, validationState: wire.validationState,
            validatedAt: wire.validatedAt, observedAt: wire.observedAt)
    }
}

extension IOSCanonicalDataSource {
    var iosURLSource: URLDataSource? {
        guard case .string(let metadataJSON)? = configuration.parameters["metadataJSON"],
              let data = metadataJSON.data(using: .utf8),
              let metadata = try? AppleJSONCodec.iso8601Decoder.decode(IOSURLDataSourceMetadata.self, from: data),
              metadata.owner == "ios.url_fetcher", metadata.source.id == UUID(uuidString: id) else { return nil }
        var source = metadata.source
        // Other clients can edit the canonical record without rewriting iOS metadata.
        source.name = name
        source.accessPolicy = URLDataSourceAccessPolicy(rawValue: accessPolicy) ?? .blocked
        source.enabled = defaultEnabled; source.canonicalRevision = revision
        source.isRefreshing = readState.status == .pending
        source.lastFetchDate = lastSuccessfulReadAtMs.map { Date(timeIntervalSince1970: Double($0) / 1_000) }
        source.lastError = [.failed, .denied, .unavailable].contains(readState.status) ? readState.diagnostic : nil
        source.validationContract = nil
        if validation.status == .verified || validation.status == .verifiedEmpty {
            guard let contract = validation.contract,
                  let decoded = try? IOSCanonicalValidationProjection.decode(contract),
                  decoded.sourceID.uuidString == id else { return nil }
            source.validationContract = decoded
        }
        return source
    }
}

extension URLDataSourceUsageRecord {
    var canonicalRecord: IOSCanonicalDataSourceUsage {
        IOSCanonicalDataSourceUsage(
            id: id.uuidString, sourceID: sourceID.uuidString, sourceTitle: sourceTitle,
            consumer: consumer, purpose: purpose, conversationID: conversationID?.uuidString,
            disclosedToCloud: disclosedToCloud, metadata: [:], usedAtMs: Int64(usedAt.timeIntervalSince1970 * 1_000))
    }
}

extension IOSCanonicalDataSourceUsage {
    var iosUsageRecord: URLDataSourceUsageRecord? {
        guard let id = UUID(uuidString: id), let sourceID = UUID(uuidString: sourceID) else { return nil }
        return URLDataSourceUsageRecord(
            id: id, sourceID: sourceID, sourceTitle: sourceTitle, consumer: consumer, purpose: purpose,
            conversationID: conversationID.flatMap(UUID.init(uuidString:)),
            usedAt: Date(timeIntervalSince1970: Double(usedAtMs) / 1_000), disclosedToCloud: disclosedToCloud)
    }
}

nonisolated enum IOSCanonicalDataSourceReadResult: Encodable {
    case succeeded(contentReference: IOSCanonicalDataSourceContentReference, observedAtMs: Int64, schemaVersion: UInt32, recordCount: UInt64)
    case empty(observedAtMs: Int64, schemaVersion: UInt32)
    case denied(authorization: IOSCanonicalDataSourceAuthorization, diagnostic: String)
    case unavailable(diagnostic: String)
    case failed(code: String, diagnostic: String)

    private enum CodingKeys: String, CodingKey {
        case status, authorization, diagnostic, code
        case contentReference = "content_reference", observedAtMs = "observed_at_ms"
        case schemaVersion = "schema_version", recordCount = "record_count"
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .succeeded(ref, obs, schema, count):
            try c.encode("succeeded", forKey: .status); try c.encode(ref, forKey: .contentReference)
            try c.encode(obs, forKey: .observedAtMs); try c.encode(schema, forKey: .schemaVersion); try c.encode(count, forKey: .recordCount)
        case let .empty(obs, schema):
            try c.encode("empty", forKey: .status); try c.encode(obs, forKey: .observedAtMs); try c.encode(schema, forKey: .schemaVersion)
        case let .denied(auth, diag):
            try c.encode("denied", forKey: .status); try c.encode(auth, forKey: .authorization); try c.encode(diag, forKey: .diagnostic)
        case let .unavailable(diag):
            try c.encode("unavailable", forKey: .status); try c.encode(diag, forKey: .diagnostic)
        case let .failed(code, diag):
            try c.encode("failed", forKey: .status); try c.encode(code, forKey: .code); try c.encode(diag, forKey: .diagnostic)
        }
    }
}

nonisolated enum IOSCanonicalDataSourceSelectionReason: String, Codable {
    case ready, readyEmpty = "ready_empty", disabledByDefault = "disabled_by_default"
    case disabledForConversation = "disabled_for_conversation", lifecycleNotReady = "lifecycle_not_ready"
    case authorizationUnavailable = "authorization_unavailable", validationUnavailable = "validation_unavailable"
    case refreshRequired = "refresh_required", readPending = "read_pending", readUnavailable = "read_unavailable"
}

nonisolated struct IOSCanonicalDataSourceContextSelection: Decodable, Equatable {
    let sourceID: String; let sourceRevision: Int64; let enabled, canSelect: Bool
    let policyReason: String?; let usable, shouldRefresh: Bool
    let reason: IOSCanonicalDataSourceSelectionReason
    let contentReference: IOSCanonicalDataSourceContentReference?
    let observedAtMs: Int64?; let schemaVersion: UInt32?
    enum CodingKeys: String, CodingKey {
        case enabled, usable, reason
        case canSelect = "can_select", policyReason = "policy_reason", sourceID = "source_id"
        case sourceRevision = "source_revision", shouldRefresh = "should_refresh"
        case contentReference = "content_reference", observedAtMs = "observed_at_ms", schemaVersion = "schema_version"
    }
}

nonisolated struct IOSContextMaintenancePlan: Codable, Sendable {
    let source: IOSContextCompactionSource
    let input: AgentCoreContextPrepareInput
    let output: AgentCoreContextPrepareResponse
    let instructions: String?
}

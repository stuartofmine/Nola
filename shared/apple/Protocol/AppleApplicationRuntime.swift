// SPDX-License-Identifier: Apache-2.0
// Shared FFI command dispatch, envelopes, codecs, and canonical DTOs for macOS & iOS.

import Foundation

nonisolated enum AppleApplicationJSONCodec {
    static func makeEncoder() -> JSONEncoder {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }

    static func makeDecoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }

    static func decodeListResponse<Element: Decodable>(_ response: Data, wrapperKeys: [String]) throws -> [Element] {
        let decoder = makeDecoder()
        if let list = try? decoder.decode([Element].self, from: response) { return list }
        if let object = try? JSONSerialization.jsonObject(with: response) as? [String: Any],
           let list: [Element] = try decodeListObject(object, wrapperKeys: wrapperKeys) {
            return list
        }
        return try decoder.decode([Element].self, from: response)
    }

    static func decodeBoolResponse(_ response: Data) throws -> Bool {
        let decoder = makeDecoder()
        if let boolValue = try? decoder.decode(Bool.self, from: response) { return boolValue }
        if let object = try? JSONSerialization.jsonObject(with: response),
           let value = decodeBoolObject(object) {
            return value
        }
        return try decoder.decode(Bool.self, from: response)
    }

    static func decodeListObject<Element: Decodable>(_ result: Any, wrapperKeys: [String]) throws -> [Element]? {
        let decoder = makeDecoder()
        if let array = result as? [Any] {
            return try decoder.decode([Element].self, from: JSONSerialization.data(withJSONObject: array, options: [.fragmentsAllowed]))
        }
        if let object = result as? [String: Any] {
            for key in wrapperKeys {
                if let array = object[key] as? [Any] {
                    return try decoder.decode([Element].self, from: JSONSerialization.data(withJSONObject: array, options: [.fragmentsAllowed]))
                }
            }
            return []
        }
        return nil
    }

    static func decodeBoolObject(_ result: Any) -> Bool? {
        if let boolValue = result as? Bool { return boolValue }
        if let object = result as? [String: Any] {
            if let deleted = object["deleted"] as? Bool { return deleted }
            if let revoked = object["revoked"] as? Bool { return revoked }
            return (object["ok"] as? Bool) ?? true
        }
        return nil
    }
}

nonisolated struct AppleConfigurationCommitResult: Decodable, Sendable {
    enum Status: String, Decodable, Equatable, Sendable { case committed, conflict, notFound = "not_found" }
    let status: Status
    let snapshot: [String: AppleCoreJSONValue]?
    let expected_revision: Int64?
    let actual_revision: Int64?
    let conversation_id: String?
}

nonisolated struct AppleDomainEnvelope<Command: Encodable>: Encodable {
    let type: String
    let command: Command
    static func skill(_ command: Command) -> Self { Self(type: "skill", command: command) }
    static func mcp(_ command: Command) -> Self { Self(type: "mcp", command: command) }
    static func context(_ command: Command) -> Self { Self(type: "context", command: command) }
    static func dataSource(_ command: Command) -> Self { Self(type: "data_source", command: command) }
    static func memory(_ command: Command) -> Self { Self(type: "memory", command: command) }
    static func model(_ command: Command) -> Self { Self(type: "model", command: command) }
    static func conversationPlan(_ command: Command) -> Self { Self(type: "conversation_plan", command: command) }
}

nonisolated struct AppleAnyEncodable: Encodable {
    private let encodeImpl: (Encoder) throws -> Void
    init(_ value: any Encodable) { encodeImpl = { try value.encode(to: $0) } }
    func encode(to encoder: Encoder) throws { try encodeImpl(encoder) }
}

nonisolated struct AppleDynamicRPCCommand: Encodable {
    private struct Key: CodingKey {
        let stringValue: String; var intValue: Int? { nil }
        init(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { nil }
    }
    let fields: [String: AppleAnyEncodable]
    init(_ params: [String: (any Encodable)?]) {
        var mapped: [String: AppleAnyEncodable] = [:]
        for (k, v) in params { if let v { mapped[k] = AppleAnyEncodable(v) } }
        self.fields = mapped
    }
    init(type: String, _ params: [String: (any Encodable)?] = [:]) {
        var all = params; all["type"] = type
        self.init(all)
    }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Key.self)
        for (k, v) in fields { try c.encode(v, forKey: Key(stringValue: k)) }
    }
}

nonisolated struct AppleUnknownEffectRecoveryTarget: Codable, Equatable, Sendable {
    let effect_id, request_id, attempt_id, worker_generation, lease_owner, lease_token: String
    let expected_attempt_revision: Int64
    var effectID: String { effect_id }; var requestID: String { request_id }; var attemptID: String { attempt_id }
    var workerGeneration: String { worker_generation }; var leaseOwner: String { lease_owner }
    var leaseToken: String { lease_token }; var expectedAttemptRevision: Int64 { expected_attempt_revision }
    init(effectID: String, requestID: String, attemptID: String, workerGeneration: String, leaseOwner: String, leaseToken: String, expectedAttemptRevision: Int64) {
        self.effect_id = effectID; self.request_id = requestID; self.attempt_id = attemptID
        self.worker_generation = workerGeneration; self.lease_owner = leaseOwner; self.lease_token = leaseToken
        self.expected_attempt_revision = expectedAttemptRevision
    }
    init(effect_id: String, request_id: String, attempt_id: String, worker_generation: String, lease_owner: String, lease_token: String, expected_attempt_revision: Int64) {
        self.init(effectID: effect_id, requestID: request_id, attemptID: attempt_id, workerGeneration: worker_generation, leaseOwner: lease_owner, leaseToken: lease_token, expectedAttemptRevision: expected_attempt_revision)
    }
}

nonisolated struct AppleUnknownEffectRecoveryInspection: Codable, Equatable, Sendable {
    let conversation_id, run_id, assistant_message_id, invocation_config_digest: String
    let targets: [AppleUnknownEffectRecoveryTarget]
    let retry_allowed: Bool
    let independent_pending_effects: UInt64
    var conversationID: String { conversation_id }; var runID: String { run_id }
    var assistantMessageID: String { assistant_message_id }; var invocationConfigDigest: String { invocation_config_digest }
    var retryAllowed: Bool { retry_allowed }; var independentPendingEffects: UInt64 { independent_pending_effects }
    init(conversationID: String, runID: String, assistantMessageID: String, invocationConfigDigest: String, targets: [AppleUnknownEffectRecoveryTarget], retryAllowed: Bool, independentPendingEffects: UInt64) {
        self.conversation_id = conversationID; self.run_id = runID; self.assistant_message_id = assistantMessageID
        self.invocation_config_digest = invocationConfigDigest; self.targets = targets
        self.retry_allowed = retryAllowed; self.independent_pending_effects = independentPendingEffects
    }
    init(conversation_id: String, run_id: String, assistant_message_id: String, invocation_config_digest: String, targets: [AppleUnknownEffectRecoveryTarget], retry_allowed: Bool, independent_pending_effects: UInt64) {
        self.init(conversationID: conversation_id, runID: run_id, assistantMessageID: assistant_message_id, invocationConfigDigest: invocation_config_digest, targets: targets, retryAllowed: retry_allowed, independentPendingEffects: independent_pending_effects)
    }
}

nonisolated struct AppleUnknownEffectRecoveryDecision: Codable, Equatable, Sendable {
    struct Choice: Codable, Equatable, Sendable {
        enum Kind: String, Codable, Sendable { case authorizeRiskRetry = "authorize_risk_retry", keepUnknownBlocked = "keep_unknown_blocked" }
        let kind: Kind; let reason: String
    }
    let conversation_id, run_id, invocation_config_digest, resolution_id: String
    let targets: [AppleUnknownEffectRecoveryTarget]
    let choice: Choice
    let resolved_at_ms: Int64
    var conversationID: String { conversation_id }; var runID: String { run_id }
    var invocationConfigDigest: String { invocation_config_digest }; var resolutionID: String { resolution_id }
    var resolvedAtMs: Int64 { resolved_at_ms }
    init(conversationID: String, runID: String, invocationConfigDigest: String, resolutionID: String, targets: [AppleUnknownEffectRecoveryTarget], choice: Choice, resolvedAtMs: Int64) {
        self.conversation_id = conversationID; self.run_id = runID; self.invocation_config_digest = invocationConfigDigest
        self.resolution_id = resolutionID; self.targets = targets; self.choice = choice; self.resolved_at_ms = resolvedAtMs
    }
    init(conversation_id: String, run_id: String, invocation_config_digest: String, resolution_id: String, targets: [AppleUnknownEffectRecoveryTarget], choice: Choice, resolved_at_ms: Int64) {
        self.init(conversationID: conversation_id, runID: run_id, invocationConfigDigest: invocation_config_digest, resolutionID: resolution_id, targets: targets, choice: choice, resolvedAtMs: resolved_at_ms)
    }
    static func validID(_ value: String) -> Bool {
        !value.isEmpty && value.utf8.count <= 512 && value.trimmingCharacters(in: .whitespacesAndNewlines) == value
            && value.unicodeScalars.allSatisfy { !CharacterSet.controlCharacters.contains($0) }
    }
    func isValid() -> Bool {
        guard [conversation_id, run_id, invocation_config_digest, resolution_id].allSatisfy(Self.validID),
              resolved_at_ms >= 0, (1...256).contains(targets.count),
              !choice.reason.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              choice.reason.utf8.count <= 4096 else { return false }
        return targets.allSatisfy {
            [$0.effect_id, $0.request_id, $0.attempt_id, $0.worker_generation, $0.lease_owner, $0.lease_token].allSatisfy(Self.validID)
                && $0.expected_attempt_revision > 0 && $0.expected_attempt_revision < Int64.max
        }
    }
}

nonisolated struct AppleUnknownEffectRecoveryReply: Codable, Equatable, Sendable {
    enum Outcome: String, Codable, Sendable {
        case retryAuthorized = "retry_authorized", unknownPreservedBlocked = "unknown_preserved_blocked", rejected, conflict
    }
    let outcome: Outcome
    let resolution_id, run_id, code: String?
    var resolutionID: String? { resolution_id }; var runID: String? { run_id }
    func isValid(for decision: AppleUnknownEffectRecoveryDecision) -> Bool {
        switch outcome {
        case .retryAuthorized, .unknownPreservedBlocked:
            return resolution_id == decision.resolution_id && run_id == decision.run_id && code == nil
                && (outcome == .retryAuthorized) == (decision.choice.kind == .authorizeRiskRetry)
        case .rejected, .conflict:
            return code?.isEmpty == false && resolution_id == nil && run_id == nil
        }
    }
}

nonisolated struct AppleTypedCommand: Encodable { let type: String }
nonisolated struct AppleInputCommand<Input: Encodable>: Encodable { let type: String; let input: Input }
nonisolated struct AppleIDCommand: Encodable { let type: String; let id: String }
nonisolated struct AppleLimitCommand: Encodable { let type: String; let limit: Int }
nonisolated struct AppleDeleteCommand: Encodable {
    let type: String; let id: String; let deleted_at_ms: Int64
    init(type: String, id: String, deletedAtMs: Int64) { self.type = type; self.id = id; self.deleted_at_ms = deletedAtMs }
}
nonisolated struct AppleRevisionDeleteCommand: Encodable { let type: String; let id: String; let expected_revision: Int64; let deleted_at_ms: Int64 }
nonisolated struct AppleConversationIDCommand: Encodable {
    let type: String; let conversation_id: String
    init(type: String, conversationID: String) { self.type = type; self.conversation_id = conversationID }
}
nonisolated struct AppleProductSettingWriteCommand: Encodable { let type: String; let key: String; let value_json: String; let updated_at_ms: Int64 }
nonisolated struct AppleProductSettingKeyCommand: Encodable { let type: String; let key: String }
nonisolated struct ApplePutProductSettingCheckedCommand: Encodable { let type = "put_product_setting_checked"; let key: String; let value_json: String; let expected_revision: Int64?; let updated_at_ms: Int64 }
nonisolated struct AppleResolveSyncChangeCommand: Encodable { let type: String; let operation_id: String; let status: String; let remote_cursor: Int64?; let resolved_at_ms: Int64 }
nonisolated struct AppleSyncCursorCommand: Encodable { let type: String; let replica_id: String }
nonisolated struct AppleSaveSyncCursorCommand: Encodable { let type: String; let replica_id: String; let cursor: Int64; let updated_at_ms: Int64 }
nonisolated struct AppleResetModelParametersCommand: Encodable { let type = "reset_parameters"; let profile_ids: [String]; let parameters_json: String; let updated_at_ms: Int64 }
nonisolated struct AppleDataSourceValidationSuccess: Encodable { let status = "succeeded"; let contract: [String: AppleCoreScalarJSON] }
nonisolated struct AppleDataSourceValidationFailure: Encodable { let status = "failed"; let code: String; let diagnostic: String }
nonisolated struct AppleUpdateDataSourceCommand: Encodable { let type = "update_configuration"; let id: String; let expected_revision: Int64; let input: AppleCanonicalDataSourceConfigurationUpdate }
nonisolated struct AppleRequestDataSourceValidationCommand: Encodable { let type = "request_validation"; let id: String; let expected_revision: Int64; let requested_at_ms: Int64 }
nonisolated struct AppleSetDataSourceEnabledCommand: Encodable { let type = "set_default_enabled"; let id: String; let expected_revision: Int64; let enabled: Bool; let updated_at_ms: Int64 }

nonisolated struct AppleApplyRemoteSyncPageCommand: Encodable {
    struct Input: Encodable { let replica_id: String; let changes: [AppleCanonicalRemoteSyncChange]; let next_cursor: Int64; let applied_at_ms: Int64 }
    let type: String; let input: Input
}

nonisolated struct AppleMCPWriteCommand: Encodable {
    let type: String; let id: String; let display_name: String; let enabled: Bool
    let configuration_json: String; let expected_revision: Int64?; let created_at_ms: Int64?; let updated_at_ms: Int64?
    init(type: String, id: String, displayName: String, enabled: Bool, configurationJSON: String,
         expectedRevision: Int64?, createdAtMs: Int64?, updatedAtMs: Int64?) {
        self.type = type; self.id = id; self.display_name = displayName; self.enabled = enabled
        self.configuration_json = configurationJSON; self.expected_revision = expectedRevision
        self.created_at_ms = createdAtMs; self.updated_at_ms = updatedAtMs
    }
}

nonisolated struct AppleSkillToggleCommand: Encodable {
    let type = "set_enabled_checked"; let id: String; let enabled: Bool; let expected_revision: Int64; let updated_at_ms: Int64
    init(id: String, enabled: Bool, expectedRevision: Int64, updatedAtMs: Int64) {
        self.id = id; self.enabled = enabled; self.expected_revision = expectedRevision; self.updated_at_ms = updatedAtMs
    }
}

nonisolated struct AppleSkillRevisionInputCommand<Input: Encodable>: Encodable {
    let type: String; let input: Input; let expected_revision: Int64
    init(type: String, input: Input, expectedRevision: Int64) {
        self.type = type; self.input = input; self.expected_revision = expectedRevision
    }
}

nonisolated struct AppleRecordDataSourceValidationCommand<Result: Encodable>: Encodable {
    let type = "record_validation"; let id: String; let validation_token: String; let result: Result; let recorded_at_ms: Int64
    init(id: String, validationToken: String, result: Result, recordedAtMs: Int64) {
        self.id = id; self.validation_token = validationToken; self.result = result; self.recorded_at_ms = recordedAtMs
    }
}

nonisolated protocol AppleApplicationCommandExecutor: Sendable {
    func executeCommand<Command: Encodable, Result: Decodable>(_ command: Command) throws -> Result
    func executeOptionalCommand<Command: Encodable, Result: Decodable>(_ command: Command) throws -> Result?
    func executeListCommand<Command: Encodable, Element: Decodable>(_ command: Command, wrapperKeys: [String]) throws -> [Element]
    func executeBoolCommand<Command: Encodable>(_ command: Command) throws -> Bool
}

nonisolated extension AppleApplicationCommandExecutor {
    // MARK: - Product Settings

    func putProductSetting(key: String, valueJSON: String, updatedAtMs: Int64) throws -> AppleCanonicalProductSetting {
        try executeCommand(AppleProductSettingWriteCommand(type: "put_product_setting", key: key, value_json: valueJSON, updated_at_ms: updatedAtMs))
    }
    func productSetting(key: String) throws -> AppleCanonicalProductSetting? {
        try executeOptionalCommand(AppleProductSettingKeyCommand(type: "get_product_setting", key: key))
    }
    func putProductSettingChecked(key: String, valueJSON: String, expectedRevision: Int64?, updatedAtMs: Int64) throws -> AppleCanonicalProductSetting {
        try executeCommand(ApplePutProductSettingCheckedCommand(key: key, value_json: valueJSON, expected_revision: expectedRevision, updated_at_ms: updatedAtMs))
    }
    @discardableResult
    func deleteProductSetting(key: String) throws -> Bool {
        try executeBoolCommand(AppleProductSettingKeyCommand(type: "delete_product_setting", key: key))
    }

    // MARK: - Sync

    func pendingSyncChanges(limit: Int = 100) throws -> [AppleCanonicalPendingSyncChange] {
        try executeListCommand(AppleLimitCommand(type: "pending_sync_changes", limit: max(1, limit)), wrapperKeys: ["changes", "items", "records"])
    }
    @discardableResult
    func resolveSyncChange(operationID: String, status: String, remoteCursor: Int64?, resolvedAtMs: Int64) throws -> Bool {
        try executeBoolCommand(AppleResolveSyncChangeCommand(type: "resolve_sync_change", operation_id: operationID, status: status, remote_cursor: remoteCursor, resolved_at_ms: resolvedAtMs))
    }
    func syncCursor(replicaID: String) throws -> AppleCanonicalSyncCursor? {
        try executeOptionalCommand(AppleSyncCursorCommand(type: "get_sync_cursor", replica_id: replicaID))
    }
    func saveSyncCursor(replicaID: String, cursor: Int64, updatedAtMs: Int64) throws -> AppleCanonicalSyncCursor {
        try executeCommand(AppleSaveSyncCursorCommand(type: "save_sync_cursor", replica_id: replicaID, cursor: cursor, updated_at_ms: updatedAtMs))
    }
    func applyRemoteSyncPage(replicaID: String, changes: [AppleCanonicalRemoteSyncChange], nextCursor: Int64, appliedAtMs: Int64) throws -> AppleCanonicalRemoteSyncPageResult {
        try executeCommand(AppleApplyRemoteSyncPageCommand(type: "apply_remote_sync_page", input: .init(replica_id: replicaID, changes: changes, next_cursor: nextCursor, applied_at_ms: appliedAtMs)))
    }

    // MARK: - Models

    func upsertModelProfile(_ input: AppleCanonicalModelProfile) throws {
        let _: AppleCoreJSONValue? = try executeOptionalCommand(AppleDomainEnvelope.model(AppleInputCommand(type: "upsert_profile", input: input)))
    }
    func resetModelParameters(profileIDs: [String], parametersJSON: String, updatedAtMs: Int64) throws {
        let _: AppleCoreJSONValue? = try executeOptionalCommand(AppleDomainEnvelope.model(AppleResetModelParametersCommand(profile_ids: profileIDs, parameters_json: parametersJSON, updated_at_ms: updatedAtMs)))
    }
    func modelProfile(_ id: String) throws -> AppleCanonicalModelProfile? {
        try executeOptionalCommand(AppleDomainEnvelope.model(AppleIDCommand(type: "get_profile", id: id)))
    }
    func modelProfile(id: String) throws -> AppleCanonicalModelProfile? { try modelProfile(id) }
    func listModelProfiles() throws -> [AppleCanonicalModelProfile] {
        try executeListCommand(AppleDomainEnvelope.model(AppleTypedCommand(type: "list_profiles")), wrapperKeys: ["profiles", "items", "records"])
    }
    @discardableResult
    func deleteModelProfile(_ id: String, deletedAtMs: Int64) throws -> Bool {
        try executeBoolCommand(AppleDomainEnvelope.model(AppleDeleteCommand(type: "delete_profile", id: id, deletedAtMs: deletedAtMs)))
    }
    @discardableResult
    func deleteModelProfile(id: String) throws -> Bool {
        try deleteModelProfile(id, deletedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
    }

    // MARK: - Skills

    func skillEditor(_ id: String) throws -> AppleCanonicalSkillEditor? {
        try executeOptionalCommand(AppleDomainEnvelope.skill(AppleIDCommand(type: "get_editor", id: id)))
    }
    func skillEditor(id: String) throws -> AppleCanonicalSkillEditor? { try skillEditor(id) }
    func setSkillEnabled(_ expected: AppleCanonicalSkillEditor, enabled: Bool, updatedAtMs: Int64) throws -> AppleCanonicalSkillEditor {
        try executeCommand(AppleDomainEnvelope.skill(AppleSkillToggleCommand(id: expected.record.id, enabled: enabled, expectedRevision: expected.revision, updatedAtMs: updatedAtMs)))
    }
    func setSkillEnabled(_ enabled: Bool, expected: AppleCanonicalSkillEditor, updatedAtMs: Int64) throws -> AppleCanonicalSkillEditor {
        try setSkillEnabled(expected, enabled: enabled, updatedAtMs: updatedAtMs)
    }
    @discardableResult
    func deleteUserSkill(_ expected: AppleCanonicalSkillEditor, deletedAtMs: Int64) throws -> Bool {
        try executeBoolCommand(AppleDomainEnvelope.skill(AppleRevisionDeleteCommand(type: "delete_user_checked", id: expected.record.id, expected_revision: expected.revision, deleted_at_ms: deletedAtMs)))
    }
    @discardableResult
    func deleteUserSkill(expected: AppleCanonicalSkillEditor, deletedAtMs: Int64) throws -> Bool {
        try deleteUserSkill(expected, deletedAtMs: deletedAtMs)
    }
    @discardableResult
    func deleteUserSkill(id: String, deletedAtMs: Int64) throws -> Bool {
        try executeBoolCommand(AppleDomainEnvelope.skill(AppleDeleteCommand(type: "delete_user", id: id, deletedAtMs: deletedAtMs)))
    }
    func listSkills() throws -> [AppleCanonicalSkill] {
        try executeListCommand(AppleDomainEnvelope.skill(AppleTypedCommand(type: "list")), wrapperKeys: ["skills", "items", "records"])
    }

    // MARK: - MCP Servers

    @discardableResult
    func deleteMCPServer(_ expected: AppleCanonicalMCPServer, deletedAtMs: Int64) throws -> Bool {
        try executeBoolCommand(AppleDomainEnvelope.mcp(AppleRevisionDeleteCommand(type: "delete_checked", id: expected.id, expected_revision: expected.revision, deleted_at_ms: deletedAtMs)))
    }
    @discardableResult
    func deleteMCPServer(expected: AppleCanonicalMCPServer, deletedAtMs: Int64) throws -> Bool {
        try deleteMCPServer(expected, deletedAtMs: deletedAtMs)
    }
    @discardableResult
    func deleteMCPServer(id: String, deletedAtMs: Int64) throws -> Bool {
        try executeBoolCommand(AppleDomainEnvelope.mcp(AppleDeleteCommand(type: "delete", id: id, deletedAtMs: deletedAtMs)))
    }
    func listMCPServers() throws -> [AppleCanonicalMCPServer] {
        try executeListCommand(AppleDomainEnvelope.mcp(AppleTypedCommand(type: "list")), wrapperKeys: ["servers", "items", "records"])
    }

    // MARK: - Data Sources

    func createDataSourceDraft(_ input: AppleCanonicalDataSourceDraft) throws -> AppleCanonicalDataSource {
        try executeCommand(AppleDomainEnvelope.dataSource(AppleInputCommand(type: "create_draft", input: input)))
    }
    func updateDataSourceConfiguration(id: String, expectedRevision: Int64, input: AppleCanonicalDataSourceConfigurationUpdate) throws -> AppleCanonicalDataSource {
        try executeCommand(AppleDomainEnvelope.dataSource(AppleUpdateDataSourceCommand(id: id, expected_revision: expectedRevision, input: input)))
    }
    func requestDataSourceValidation(id: String, expectedRevision: Int64, requestedAtMs: Int64) throws -> AppleCanonicalDataSource {
        try executeCommand(AppleDomainEnvelope.dataSource(AppleRequestDataSourceValidationCommand(id: id, expected_revision: expectedRevision, requested_at_ms: requestedAtMs)))
    }
    func setDataSourceDefaultEnabled(id: String, expectedRevision: Int64, enabled: Bool, updatedAtMs: Int64) throws -> AppleCanonicalDataSource {
        try executeCommand(AppleDomainEnvelope.dataSource(AppleSetDataSourceEnabledCommand(id: id, expected_revision: expectedRevision, enabled: enabled, updated_at_ms: updatedAtMs)))
    }
    func dataSource(id: String) throws -> AppleCanonicalDataSource? {
        try executeOptionalCommand(AppleDomainEnvelope.dataSource(AppleIDCommand(type: "get", id: id)))
    }
    func listDataSources() throws -> [AppleCanonicalDataSource] {
        try executeListCommand(AppleDomainEnvelope.dataSource(AppleTypedCommand(type: "list")), wrapperKeys: ["sources", "data_sources", "items", "records"])
    }
    @discardableResult
    func deleteDataSource(_ id: String, expectedRevision: Int64, deletedAtMs: Int64) throws -> Bool {
        try executeBoolCommand(AppleDomainEnvelope.dataSource(AppleRevisionDeleteCommand(type: "delete", id: id, expected_revision: expectedRevision, deleted_at_ms: deletedAtMs)))
    }
    @discardableResult
    func deleteDataSource(id: String, expectedRevision: Int64, deletedAtMs: Int64) throws -> Bool {
        try deleteDataSource(id, expectedRevision: expectedRevision, deletedAtMs: deletedAtMs)
    }

    // MARK: - Memories

    func listMemories(limit: Int = 100) throws -> [AppleCanonicalMemoryRecord] {
        try executeListCommand(AppleDomainEnvelope.memory(AppleLimitCommand(type: "list", limit: max(1, limit))), wrapperKeys: ["memories", "items", "records"])
    }
    @discardableResult
    func deleteMemory(id: String, deletedAtMs: Int64) throws -> Bool {
        try executeBoolCommand(AppleDomainEnvelope.memory(AppleDeleteCommand(type: "delete", id: id, deletedAtMs: deletedAtMs)))
    }

    // MARK: - Automations

    func enqueueAutomationRun(_ input: AppleCanonicalAutomationRun) throws -> AppleCanonicalAutomationRun {
        try executeCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: AppleInputCommand(type: "enqueue", input: input))))
    }
    func claimAutomationRun(id: String, workerID: String, leaseToken: String, nowMs: Int64, leaseUntilMs: Int64) throws -> Bool {
        try executeCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: AutomationLeaseCommand(type: "claim", id: id, workerID: workerID, leaseToken: leaseToken, nowMs: nowMs, leaseUntilMs: leaseUntilMs))))
    }
    func heartbeatAutomationRun(id: String, leaseToken: String, nowMs: Int64, leaseUntilMs: Int64) throws -> Bool {
        try executeCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: AutomationHeartbeatCommand(type: "heartbeat", id: id, leaseToken: leaseToken, nowMs: nowMs, leaseUntilMs: leaseUntilMs))))
    }
    func observeAutomationExecution(occurrenceID: String) throws -> AppleAutomationExecutionObservation {
        try executeCommand(AppleAutomationExecutionCommand(type: "observe_automation_execution", occurrenceID: occurrenceID))
    }
    func reconcileAutomationExecution(occurrenceID: String, reconciledAtMs: Int64) throws -> AppleAutomationExecutionReceipt<AppleCoreJSONValue>? {
        try executeOptionalCommand(AppleAutomationExecutionCommand(type: "reconcile_automation_execution", occurrenceID: occurrenceID, reconciledAtMs: reconciledAtMs))
    }
    func observeAutomationWorker(lease: AppleAutomationExecutionLease, observation: AppleAutomationWorkerObservation, observedAtMs: Int64) throws -> Bool {
        try executeCommand(AppleAutomationExecutionCommand(type: "observe_automation_worker", lease: lease, observation: observation, observedAtMs: observedAtMs))
    }
    func ackAutomationNotification(occurrenceID: String, notificationID: String, deliveredAtMs: Int64) throws -> Bool {
        try executeCommand(AppleAutomationExecutionCommand(type: "ack_automation_notification", occurrenceID: occurrenceID, notificationID: notificationID, deliveredAtMs: deliveredAtMs))
    }
    func listPendingAutomationExecutions(afterOccurrenceID: String?, limit: Int) throws -> [String] {
        try executeListCommand(AppleAutomationExecutionCommand(type: "list_pending_automation_executions", afterOccurrenceID: afterOccurrenceID, limit: limit), wrapperKeys: ["executions", "occurrences", "items", "records"])
    }
    func loadAutomationRun(id: String) throws -> AppleCanonicalAutomationRun? {
        try executeOptionalCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: AutomationIDCommand(type: "load", id: id))))
    }
    func listAutomationRuns(automationID: String? = nil, limit: Int = 200) throws -> [AppleCanonicalAutomationRun] {
        try executeListCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: ListAutomationRunsCommand(type: "list", automationID: automationID, limit: max(1, limit)))), wrapperKeys: ["runs", "items", "records"])
    }

    // MARK: - Conversations & Generative UI

    func conversationSourceOwner(conversationID: String) throws -> AppleConversationSourceOwner {
        try executeCommand(AppleConversationIDCommand(type: "load_conversation_source_owner", conversationID: conversationID))
    }
    func selectConversationExecution(_ command: SelectConversationExecutionCommand<AppleCoreJSONValue>) throws -> AppleConfigurationCommitResult {
        try executeCommand(command)
    }
    func setConversationPermission(_ command: SetConversationPermissionCommand) throws -> AppleConfigurationCommitResult {
        try executeCommand(command)
    }
    func listUISurfaces(conversationID: String) throws -> [AppleUISnapshot<AppleCoreJSONValue>] {
        try executeCommand(AppleUIListCommand(conversation_id: conversationID))
    }
    func previewUISurface(_ input: AppleUIPreviewInput<AppleCoreJSONValue>) throws -> AppleUIPreviewResult<AppleCoreJSONValue> {
        try executeCommand(AppleUIPreviewCommand(input: input))
    }
    func readUISurfaceChanges(identity: AppleUISurfaceIdentity, baseRevision: UInt64?) throws -> AppleUISurfaceUpdate<AppleCoreJSONValue> {
        try executeCommand(AppleUIReadChangesCommand(identity: identity, base_revision: baseRevision))
    }
    func readUISurfaceRevision(identity: AppleUISurfaceIdentity, revision: UInt64) throws -> AppleUISnapshot<AppleCoreJSONValue>? {
        try executeCommand(AppleUIReadRevisionCommand(identity: identity, revision: revision))
    }
}

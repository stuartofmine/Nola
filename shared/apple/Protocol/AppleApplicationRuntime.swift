// SPDX-License-Identifier: AGPL-3.0-only
// Shared FFI command dispatch, envelopes, codecs, and canonical DTOs for macOS & iOS.

import Foundation

nonisolated enum AppleApplicationJSONCodec {
    private static let snakeCaseISOEncoder: JSONEncoder = {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        e.dateEncodingStrategy = .iso8601
        return e
    }()

    static func makeEncoder() -> JSONEncoder { snakeCaseISOEncoder }
    static func makeDecoder() -> JSONDecoder { AppleJSONCodec.iso8601Decoder }

    static func decodeListResponse<Element: Decodable>(_ response: Data, wrapperKeys: [String]) throws -> [Element] {
        let decoder = makeDecoder()
        if let list = try? decoder.decode([Element].self, from: response) { return list }
        if let obj = try? JSONSerialization.jsonObject(with: response) as? [String: Any],
           let list: [Element] = try decodeListObject(obj, wrapperKeys: wrapperKeys) { return list }
        return try decoder.decode([Element].self, from: response)
    }

    static func decodeBoolResponse(_ response: Data) throws -> Bool {
        let decoder = makeDecoder()
        if let value = try? decoder.decode(Bool.self, from: response) { return value }
        if let obj = try? JSONSerialization.jsonObject(with: response), let value = decodeBoolObject(obj) { return value }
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
        if let b = result as? Bool { return b }
        guard let obj = result as? [String: Any] else { return nil }
        return (obj["deleted"] as? Bool) ?? (obj["revoked"] as? Bool) ?? (obj["ok"] as? Bool) ?? true
    }
}

nonisolated struct AppleConfigurationCommitResult: Decodable, Sendable {
    enum Status: String, Decodable, Equatable, Sendable { case committed, conflict, notFound = "not_found" }
    let status: Status; let snapshot: [String: AppleCoreJSONValue]?
    let expected_revision, actual_revision: Int64?; let conversation_id: String?
}

nonisolated struct AppleDomainEnvelope<Command: Encodable>: Encodable {
    let type: String; let command: Command
    static func skill(_ c: Command) -> Self { Self(type: "skill", command: c) }
    static func mcp(_ c: Command) -> Self { Self(type: "mcp", command: c) }
    static func context(_ c: Command) -> Self { Self(type: "context", command: c) }
    static func dataSource(_ c: Command) -> Self { Self(type: "data_source", command: c) }
    static func memory(_ c: Command) -> Self { Self(type: "memory", command: c) }
    static func model(_ c: Command) -> Self { Self(type: "model", command: c) }
    static func conversationPlan(_ c: Command) -> Self { Self(type: "conversation_plan", command: c) }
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
    init(_ params: [String: (any Encodable)?]) { fields = params.compactMapValues { $0.map(AppleAnyEncodable.init) } }
    init(type: String, _ params: [String: (any Encodable)?] = [:]) { var all = params; all["type"] = type; self.init(all) }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Key.self)
        for (k, v) in fields { try c.encode(v, forKey: Key(stringValue: k)) }
    }
}

nonisolated struct AppleTypedCommand: Encodable { let type: String }
nonisolated struct AppleListProfilesCommand: Encodable { let type = "list_profiles", include_off = true }
nonisolated struct AppleInputCommand<Input: Encodable>: Encodable { let type: String; let input: Input }
nonisolated struct AppleIDCommand: Encodable { let type, id: String }
nonisolated struct AppleLimitCommand: Encodable { let type: String; let limit: Int }
nonisolated struct AppleDeleteCommand: Encodable {
    let type, id: String; let deleted_at_ms: Int64
    init(type: String, id: String, deletedAtMs: Int64) { self.type = type; self.id = id; self.deleted_at_ms = deletedAtMs }
}
nonisolated struct AppleSkillPlaceCommand: Encodable { let type: String; let id: String?; let enabled: Bool?; let workspace_root: String? }
nonisolated struct AppleSkillTexts: Encodable { let id: String; let display_name, summary: String?; let instructions_text: String }
nonisolated struct AppleRevisionCommand: Encodable { let type, id: String; let expected_revision: Int64 }
nonisolated struct AppleRevisionDeleteCommand: Encodable { let type, id: String; let expected_revision, deleted_at_ms: Int64 }
nonisolated struct AppleConversationIDCommand: Encodable {
    let type, conversation_id: String
    init(type: String, conversationID: String) { self.type = type; self.conversation_id = conversationID }
}
nonisolated struct AppleProductSettingWriteCommand: Encodable { let type, key, value_json: String; let updated_at_ms: Int64 }
nonisolated struct AppleProductSettingKeyCommand: Encodable { let type, key: String }
nonisolated struct ApplePutProductSettingCheckedCommand: Encodable { let type = "put_product_setting_checked"; let key, value_json: String; let expected_revision: Int64?; let updated_at_ms: Int64 }
nonisolated struct AppleResetModelParametersCommand: Encodable { let type = "reset_parameters"; let profile_ids: [String]; let parameters_json: String; let updated_at_ms: Int64 }
nonisolated struct AppleDataSourceValidationSuccess: Encodable { let status = "succeeded"; let contract: [String: AppleCoreScalarJSON] }
nonisolated struct AppleDataSourceValidationFailure: Encodable { let status = "failed"; let code, diagnostic: String }
nonisolated struct AppleUpdateDataSourceCommand: Encodable { let type = "update_configuration"; let id: String; let expected_revision: Int64; let input: AppleCanonicalDataSourceConfigurationUpdate }
nonisolated struct AppleRequestDataSourceValidationCommand: Encodable { let type = "request_validation"; let id: String; let expected_revision, requested_at_ms: Int64 }
nonisolated struct AppleSetDataSourceEnabledCommand: Encodable { let type = "set_default_enabled"; let id: String; let expected_revision: Int64; let enabled: Bool; let updated_at_ms: Int64 }
nonisolated struct AppleMCPWriteCommand: Encodable {
    let type, id, display_name: String; let enabled: Bool; let configuration_json: String; let expected_revision, created_at_ms, updated_at_ms: Int64?
    init(type: String, id: String, displayName: String, enabled: Bool, configurationJSON: String, expectedRevision: Int64?, createdAtMs: Int64?, updatedAtMs: Int64?) {
        self.type = type; self.id = id; display_name = displayName; self.enabled = enabled
        configuration_json = configurationJSON; expected_revision = expectedRevision; created_at_ms = createdAtMs; updated_at_ms = updatedAtMs
    }
}
nonisolated struct AppleSkillToggleCommand: Encodable {
    let type = "set_enabled_checked"; let id: String; let enabled: Bool; let expected_revision, updated_at_ms: Int64
    init(id: String, enabled: Bool, expectedRevision: Int64, updatedAtMs: Int64) {
        self.id = id; self.enabled = enabled; expected_revision = expectedRevision; updated_at_ms = updatedAtMs
    }
}
nonisolated struct AppleSkillRevisionInputCommand<Input: Encodable>: Encodable {
    let type: String; let input: Input; let expected_revision: Int64
    init(type: String, input: Input, expectedRevision: Int64) { self.type = type; self.input = input; expected_revision = expectedRevision }
}
nonisolated struct AppleRecordDataSourceValidationCommand<Result: Encodable>: Encodable {
    let type = "record_validation"; let id, validation_token: String; let result: Result; let recorded_at_ms: Int64
    init(id: String, validationToken: String, result: Result, recordedAtMs: Int64) {
        self.id = id; validation_token = validationToken; self.result = result; recorded_at_ms = recordedAtMs
    }
}

nonisolated protocol AppleApplicationCommandExecutor: Sendable {
    func executeCommand<Command: Encodable, Result: Decodable>(_ command: Command) throws -> Result
    func executeOptionalCommand<Command: Encodable, Result: Decodable>(_ command: Command) throws -> Result?
    func executeListCommand<Command: Encodable, Element: Decodable>(_ command: Command, wrapperKeys: [String]) throws -> [Element]
    func executeBoolCommand<Command: Encodable>(_ command: Command) throws -> Bool
}

nonisolated extension AppleApplicationCommandExecutor {
    // Product Settings
    func putProductSetting(key: String, valueJSON: String, updatedAtMs: Int64) throws -> AppleCanonicalProductSetting { try executeCommand(AppleProductSettingWriteCommand(type: "put_product_setting", key: key, value_json: valueJSON, updated_at_ms: updatedAtMs)) }
    func productSetting(key: String) throws -> AppleCanonicalProductSetting? { try executeOptionalCommand(AppleProductSettingKeyCommand(type: "get_product_setting", key: key)) }
    func putProductSettingChecked(key: String, valueJSON: String, expectedRevision: Int64?, updatedAtMs: Int64) throws -> AppleCanonicalProductSetting { try executeCommand(ApplePutProductSettingCheckedCommand(key: key, value_json: valueJSON, expected_revision: expectedRevision, updated_at_ms: updatedAtMs)) }
    @discardableResult func deleteProductSetting(key: String) throws -> Bool { try executeBoolCommand(AppleProductSettingKeyCommand(type: "delete_product_setting", key: key)) }

    // Sync

    // Models
    func upsertModelProfile(_ input: AppleCanonicalModelProfile) throws { let _: AppleCoreJSONValue? = try executeOptionalCommand(AppleDomainEnvelope.model(AppleInputCommand(type: "upsert_profile", input: input))) }
    func resetModelParameters(profileIDs: [String], parametersJSON: String, updatedAtMs: Int64) throws { let _: AppleCoreJSONValue? = try executeOptionalCommand(AppleDomainEnvelope.model(AppleResetModelParametersCommand(profile_ids: profileIDs, parameters_json: parametersJSON, updated_at_ms: updatedAtMs))) }
    func modelProfile(_ id: String) throws -> AppleCanonicalModelProfile? { try executeOptionalCommand(AppleDomainEnvelope.model(AppleIDCommand(type: "get_profile", id: id))) }
    func modelProfile(id: String) throws -> AppleCanonicalModelProfile? { try modelProfile(id) }
    func listModelProfiles() throws -> [AppleCanonicalModelProfile] { try executeListCommand(AppleDomainEnvelope.model(AppleTypedCommand(type: "list_profiles")), wrapperKeys: ["profiles", "items", "records"]) }
    /// Also the models that a person turned off. Only the page with the switches shows those.
    func listModelProfilesWithOff() throws -> [AppleCanonicalModelProfile] { try executeListCommand(AppleDomainEnvelope.model(AppleListProfilesCommand()), wrapperKeys: ["profiles", "items", "records"]) }
    @discardableResult func deleteModelProfile(_ id: String, deletedAtMs: Int64) throws -> Bool { try executeBoolCommand(AppleDomainEnvelope.model(AppleDeleteCommand(type: "delete_profile", id: id, deletedAtMs: deletedAtMs))) }
    @discardableResult func deleteModelProfile(id: String) throws -> Bool { try deleteModelProfile(id, deletedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)) }

    // Skills
    func skillEditor(_ id: String) throws -> AppleCanonicalSkillEditor? { try executeOptionalCommand(AppleDomainEnvelope.skill(AppleIDCommand(type: "get_editor", id: id))) }
    func skillEditor(id: String) throws -> AppleCanonicalSkillEditor? { try skillEditor(id) }
    func setSkillEnabled(_ expected: AppleCanonicalSkillEditor, enabled: Bool, updatedAtMs: Int64) throws -> AppleCanonicalSkillEditor { try executeCommand(AppleDomainEnvelope.skill(AppleSkillToggleCommand(id: expected.record.id, enabled: enabled, expectedRevision: expected.revision, updatedAtMs: updatedAtMs))) }
    func setSkillEnabled(_ enabled: Bool, expected: AppleCanonicalSkillEditor, updatedAtMs: Int64) throws -> AppleCanonicalSkillEditor { try setSkillEnabled(expected, enabled: enabled, updatedAtMs: updatedAtMs) }
    @discardableResult func deleteUserSkill(_ expected: AppleCanonicalSkillEditor, deletedAtMs: Int64) throws -> Bool { try executeBoolCommand(AppleDomainEnvelope.skill(AppleRevisionDeleteCommand(type: "delete_user_checked", id: expected.record.id, expected_revision: expected.revision, deleted_at_ms: deletedAtMs))) }
    @discardableResult func deleteUserSkill(expected: AppleCanonicalSkillEditor, deletedAtMs: Int64) throws -> Bool { try deleteUserSkill(expected, deletedAtMs: deletedAtMs) }
    @discardableResult func deleteUserSkill(id: String, deletedAtMs: Int64) throws -> Bool { try executeBoolCommand(AppleDomainEnvelope.skill(AppleDeleteCommand(type: "delete_user", id: id, deletedAtMs: deletedAtMs))) }
    func skillCatalog() throws -> AppleSkillCatalog { try executeCommand(AppleDomainEnvelope.skill(AppleTypedCommand(type: "list"))) }
    func listSkills() throws -> [AppleCanonicalSkill] { try skillCatalog().skills }
    func skillLibrary(workspace: String?) throws -> AppleSkillLibrary { try executeCommand(AppleDomainEnvelope.skill(AppleSkillPlaceCommand(type: "library", id: nil, enabled: nil, workspace_root: workspace))) }
    /// Turns any Skill of the library on or off.
    func setSkillEnabled(id: String, enabled: Bool, workspace: String?) throws { let _: AppleCoreJSONValue? = try executeOptionalCommand(AppleDomainEnvelope.skill(AppleSkillPlaceCommand(type: "set_enabled", id: id, enabled: enabled, workspace_root: workspace))) }
    /// Saves new texts of a Skill. What is nil stays as it is.
    @discardableResult func rewriteSkill(_ expected: AppleCanonicalSkillEditor, name: String? = nil, summary: String? = nil, instructions: String) throws -> AppleCanonicalSkillEditor {
        let texts = AppleSkillTexts(id: expected.record.id, display_name: name, summary: summary, instructions_text: instructions)
        return try executeCommand(AppleDomainEnvelope.skill(AppleSkillRevisionInputCommand(type: "configure_user", input: texts, expectedRevision: expected.revision)))
    }
    /// Brings back the built-in Skills that the person removed. Rewritten ones stay as they are.
    func restoreBuiltInSkills() throws { let _: [AppleCanonicalSkillEditor] = try executeCommand(AppleDomainEnvelope.skill(AppleTypedCommand(type: "restore_built_ins"))) }
    /// Gives a built-in Skill its own texts back. It stays on or off as it is.
    @discardableResult func resetBuiltInSkill(_ expected: AppleCanonicalSkillEditor) throws -> AppleCanonicalSkillEditor {
        try executeCommand(AppleDomainEnvelope.skill(AppleRevisionCommand(type: "reset_built_in", id: expected.record.id, expected_revision: expected.revision)))
    }

    // MCP Servers
    @discardableResult func deleteMCPServer(_ expected: AppleCanonicalMCPServer, deletedAtMs: Int64) throws -> Bool { try executeBoolCommand(AppleDomainEnvelope.mcp(AppleRevisionDeleteCommand(type: "delete_checked", id: expected.id, expected_revision: expected.revision, deleted_at_ms: deletedAtMs))) }
    @discardableResult func deleteMCPServer(expected: AppleCanonicalMCPServer, deletedAtMs: Int64) throws -> Bool { try deleteMCPServer(expected, deletedAtMs: deletedAtMs) }
    @discardableResult func deleteMCPServer(id: String, deletedAtMs: Int64) throws -> Bool { try executeBoolCommand(AppleDomainEnvelope.mcp(AppleDeleteCommand(type: "delete", id: id, deletedAtMs: deletedAtMs))) }
    /// Both go on in the background; the state of the server tells when they are done.
    @discardableResult func checkMCPServer(id: String) throws -> AppleCanonicalMCPServer { try executeCommand(AppleDomainEnvelope.mcp(AppleIDCommand(type: "check", id: id))) }
    @discardableResult func signOutMCPServer(id: String) throws -> AppleCanonicalMCPServer { try executeCommand(AppleDomainEnvelope.mcp(AppleIDCommand(type: "sign_out", id: id))) }
    /// Starts a sign-in. The address for the browser follows, when the server has told it.
    func startMCPSignIn(id: String) throws -> AppleMCPSignIn { try executeCommand(AppleDomainEnvelope.mcp(AppleIDCommand(type: "sign_in", id: id))) }
    func mcpSignInAddress(id: String) throws -> AppleMCPSignIn { try executeCommand(AppleDomainEnvelope.mcp(AppleIDCommand(type: "sign_in_address", id: id))) }
    func listMCPServers() throws -> [AppleCanonicalMCPServer] { try executeListCommand(AppleDomainEnvelope.mcp(AppleTypedCommand(type: "list")), wrapperKeys: ["servers", "items", "records"]) }

    // Data Sources
    func createDataSourceDraft(_ input: AppleCanonicalDataSourceDraft) throws -> AppleCanonicalDataSource { try executeCommand(AppleDomainEnvelope.dataSource(AppleInputCommand(type: "create_draft", input: input))) }
    func updateDataSourceConfiguration(id: String, expectedRevision: Int64, input: AppleCanonicalDataSourceConfigurationUpdate) throws -> AppleCanonicalDataSource { try executeCommand(AppleDomainEnvelope.dataSource(AppleUpdateDataSourceCommand(id: id, expected_revision: expectedRevision, input: input))) }
    func requestDataSourceValidation(id: String, expectedRevision: Int64, requestedAtMs: Int64) throws -> AppleCanonicalDataSource { try executeCommand(AppleDomainEnvelope.dataSource(AppleRequestDataSourceValidationCommand(id: id, expected_revision: expectedRevision, requested_at_ms: requestedAtMs))) }
    func setDataSourceDefaultEnabled(id: String, expectedRevision: Int64, enabled: Bool, updatedAtMs: Int64) throws -> AppleCanonicalDataSource { try executeCommand(AppleDomainEnvelope.dataSource(AppleSetDataSourceEnabledCommand(id: id, expected_revision: expectedRevision, enabled: enabled, updated_at_ms: updatedAtMs))) }
    func dataSource(id: String) throws -> AppleCanonicalDataSource? { try executeOptionalCommand(AppleDomainEnvelope.dataSource(AppleIDCommand(type: "get", id: id))) }
    func listDataSources() throws -> [AppleCanonicalDataSource] { try executeListCommand(AppleDomainEnvelope.dataSource(AppleTypedCommand(type: "list")), wrapperKeys: ["sources", "data_sources", "items", "records"]) }
    func listDataSourcePresets() throws -> [AppleConnectorPreset] { try executeListCommand(AppleDomainEnvelope.dataSource(AppleTypedCommand(type: "list_presets")), wrapperKeys: ["presets", "items"]) }
    @discardableResult func deleteDataSource(_ id: String, expectedRevision: Int64, deletedAtMs: Int64) throws -> Bool { try executeBoolCommand(AppleDomainEnvelope.dataSource(AppleRevisionDeleteCommand(type: "delete", id: id, expected_revision: expectedRevision, deleted_at_ms: deletedAtMs))) }
    @discardableResult func deleteDataSource(id: String, expectedRevision: Int64, deletedAtMs: Int64) throws -> Bool { try deleteDataSource(id, expectedRevision: expectedRevision, deletedAtMs: deletedAtMs) }

    // Memories
    func listMemories(limit: Int = 100) throws -> [AppleCanonicalMemoryRecord] { try executeListCommand(AppleDomainEnvelope.memory(AppleLimitCommand(type: "list", limit: max(1, limit))), wrapperKeys: ["memories", "items", "records"]) }
    @discardableResult func deleteMemory(id: String, deletedAtMs: Int64) throws -> Bool { try executeBoolCommand(AppleDomainEnvelope.memory(AppleDeleteCommand(type: "delete", id: id, deletedAtMs: deletedAtMs))) }

    // Automations
    func enqueueAutomationRun(_ input: AppleCanonicalAutomationRun) throws -> AppleCanonicalAutomationRun { try executeCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: AppleInputCommand(type: "enqueue", input: input)))) }
    func claimAutomationRun(id: String, workerID: String, leaseToken: String, nowMs: Int64, leaseUntilMs: Int64) throws -> Bool { try executeCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: AutomationLeaseCommand(type: "claim", id: id, workerID: workerID, leaseToken: leaseToken, nowMs: nowMs, leaseUntilMs: leaseUntilMs)))) }
    func heartbeatAutomationRun(id: String, leaseToken: String, nowMs: Int64, leaseUntilMs: Int64) throws -> Bool { try executeCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: AutomationHeartbeatCommand(type: "heartbeat", id: id, leaseToken: leaseToken, nowMs: nowMs, leaseUntilMs: leaseUntilMs)))) }
    func observeAutomationExecution(occurrenceID: String) throws -> AppleAutomationExecutionObservation { try executeCommand(AppleAutomationExecutionCommand(type: "observe_automation_execution", occurrenceID: occurrenceID)) }
    func reconcileAutomationExecution(occurrenceID: String, reconciledAtMs: Int64) throws -> AppleAutomationExecutionReceipt<AppleCoreJSONValue>? { try executeOptionalCommand(AppleAutomationExecutionCommand(type: "reconcile_automation_execution", occurrenceID: occurrenceID, reconciledAtMs: reconciledAtMs)) }
    func observeAutomationWorker(lease: AppleAutomationExecutionLease, observation: AppleAutomationWorkerObservation, observedAtMs: Int64) throws -> Bool { try executeCommand(AppleAutomationExecutionCommand(type: "observe_automation_worker", lease: lease, observation: observation, observedAtMs: observedAtMs)) }
    func loadAutomationRun(id: String) throws -> AppleCanonicalAutomationRun? { try executeOptionalCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: AutomationIDCommand(type: "load", id: id)))) }
    func listAutomationRuns(automationID: String? = nil, limit: Int = 200) throws -> [AppleCanonicalAutomationRun] { try executeListCommand(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "run", command: ListAutomationRunsCommand(type: "list", automationID: automationID, limit: max(1, limit)))), wrapperKeys: ["runs", "items", "records"]) }

    // Conversations & Generative UI
    func conversationSourceOwner(conversationID: String) throws -> AppleConversationSourceOwner { try executeCommand(AppleConversationIDCommand(type: "load_conversation_source_owner", conversationID: conversationID)) }
    func selectConversationExecution(_ command: SelectConversationExecutionCommand<AppleCoreJSONValue>) throws -> AppleConfigurationCommitResult { try executeCommand(command) }
    func setConversationPermission(_ command: SetConversationPermissionCommand) throws -> AppleConfigurationCommitResult { try executeCommand(command) }
    func listUISurfaces(conversationID: String) throws -> [AppleUISnapshot<AppleCoreJSONValue>] { try executeCommand(AppleUIListCommand(conversation_id: conversationID)) }
    func previewUISurface(_ input: AppleUIPreviewInput<AppleCoreJSONValue>) throws -> AppleUIPreviewResult<AppleCoreJSONValue> { try executeCommand(AppleUIPreviewCommand(input: input)) }
    func readUISurfaceChanges(identity: AppleUISurfaceIdentity, baseRevision: UInt64?) throws -> AppleUISurfaceUpdate<AppleCoreJSONValue> { try executeCommand(AppleUIReadChangesCommand(identity: identity, base_revision: baseRevision)) }
    func readUISurfaceRevision(identity: AppleUISurfaceIdentity, revision: UInt64) throws -> AppleUISnapshot<AppleCoreJSONValue>? { try executeCommand(AppleUIReadRevisionCommand(identity: identity, revision: revision)) }
}

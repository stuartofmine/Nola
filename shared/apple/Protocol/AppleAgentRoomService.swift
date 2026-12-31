// SPDX-License-Identifier: AGPL-3.0-only
// Transport and ownership checks for the Core agent_room commands.
import Foundation

#if os(iOS)
typealias RoomJSON = AgentCoreJSONValue
typealias RoomServiceError = IOSApplicationRuntimeError
typealias RoomHistoryWindow = IOSConversationProjectionWindowV1
#else
typealias RoomJSON = MacCanonicalJSONValue
typealias RoomServiceError = MacApplicationPortError
typealias RoomHistoryWindow = MacCanonicalConversationWindow
#endif

nonisolated private func decodeRoomJSON<T: Decodable>(_ value: RoomJSON) throws -> T {
    try AppleJSONCodec.decoder.decode(T.self, from: AppleJSONCodec.encoder.encode(value))
}

nonisolated final class AppleAgentRoomService: Sendable {
    typealias Agent = ApplePersistentAgent<RoomJSON>
    typealias Directory = AppleAgentDirectory<RoomJSON>
    let execute: @Sendable (RoomJSON) throws -> RoomJSON
    init(execute: @escaping @Sendable (RoomJSON) throws -> RoomJSON) { self.execute = execute }
    #if os(iOS)
    convenience init(runtime: IOSApplicationRuntime) { self.init { try runtime.executeAgentCommand($0) } }
    #else
    convenience init(runtime: MacApplicationPort) { self.init { try runtime.executeAgentRoomEnvelope($0) } }
    #endif
    var timestamp: RoomJSON { .signedInteger(Int64(Date().timeIntervalSince1970 * 1000)) }
    func command<Result: Decodable>(_ value: [String: RoomJSON]) throws -> Result {
        try decodeRoomJSON(execute(.object(["type": .string("agent_room"), "command": .object(value)])))
    }
    func childHistory(conversationID: String, childID: String, beforeOrdinal: Int64? = nil) throws -> AppleExpertChildHistory<RoomHistoryWindow> {
        let result: AppleExpertChildHistory<RoomHistoryWindow> = try command([
            "type": .string("child_history"), "conversation_id": .string(conversationID),
            "child_conversation_id": .string(childID), "before_ordinal": beforeOrdinal.map(RoomJSON.signedInteger) ?? .null,
            "limit": .signedInteger(80), "content_byte_limit": .signedInteger(262_144), "locale": .string(ComposerCommand.locale),
        ])
        try result.validate(parentID: conversationID, childID: childID)
        guard result.window.projection.conversationID == childID else { throw RoomServiceError.invalidResponse }
        if result.window.hasMore {
            guard !result.window.projection.messages.isEmpty, let next = result.window.beforeOrdinal,
                  beforeOrdinal.map({ next < $0 }) ?? true else { throw RoomServiceError.invalidResponse }
        }
        return result
    }
    func childConversations(conversationID: String, limit: Int = 30, offset: Int = 0) throws -> AppleExpertChildConversations {
        let result: AppleExpertChildConversations = try command([
            "type": .string("child_conversations"), "conversation_id": .string(conversationID),
            "limit": .signedInteger(Int64(limit)), "offset": .signedInteger(Int64(offset)),
        ])
        try result.validate(parentID: conversationID, offset: offset)
        return result
    }
    func forConversation(_ conversationID: String) throws -> AppleConversationRoomAssociation? {
        let association: AppleConversationRoomAssociation? = try command(["type": .string("for_conversation"), "conversation_id": .string(conversationID)])
        if let association { try Self.validate(association, conversationID: conversationID) }
        return association
    }
    func ensureForConversation(_ conversationID: String) throws -> AppleConversationRoomAssociation {
        let association: AppleConversationRoomAssociation = try command([
            "type": .string("ensure_for_conversation"), "conversation_id": .string(conversationID), "at_ms": timestamp,
        ])
        try Self.validate(association, conversationID: conversationID)
        return association
    }
    static func validate(_ association: AppleConversationRoomAssociation, conversationID: String) throws {
        guard !conversationID.isEmpty, association.conversationID == conversationID, !association.roomID.isEmpty,
              association.roomID == association.room.room.id else {
            throw RoomServiceError.rejected("Expert conversation association ownership mismatch")
        }
    }
    func roleTemplates() throws -> AppleExpertRoleTemplateCatalog { try command(["type": .string("role_templates")]) }
    func directory() throws -> Directory { try command(["type": .string("directory")]) }
    func list(limit: Int = 50, offset: Int = 0) throws -> [AppleAgentRoomSnapshot] {
        try command(["type": .string("list"), "limit": .signedInteger(Int64(limit)), "offset": .signedInteger(Int64(offset))])
    }
    private func membership(_ type: String, agent: Agent, room: AppleAgentRoomSnapshot) throws -> AppleAgentRoomSnapshot {
        try command(["type": .string(type), "input": .object([
            "room_id": .string(room.room.id), "expected_room_revision": .signedInteger(room.revision),
            "agent_id": .string(agent.id), "expected_agent_revision": .signedInteger(agent.revision), "at_ms": timestamp,
        ])])
    }
    func rejoin(agent: Agent, room: AppleAgentRoomSnapshot) throws -> AppleAgentRoomSnapshot { try membership("rejoin", agent: agent, room: room) }
    func createAgent(id: String = UUID().uuidString.lowercased(), name: String, description: String, color: AppleIdentityColor = .blue, defaults: RoomJSON, directory: Directory) throws -> Directory {
        try command(["type": .string("configure_agent"), "input": .object([
            "id": .string(id), "name": .string(name), "description": .string(description), "color": .string(color.rawValue),
            "expected_directory_revision": directory.revision.map(RoomJSON.signedInteger) ?? .null,
            "expected_agent_revision": .null, "defaults": defaults, "availability": .string("active"), "updated_at_ms": timestamp,
        ])])
    }
    func updateAgent(_ agent: Agent, name: String, description: String, color: AppleIdentityColor? = nil, availability: String, directory: Directory, defaults: RoomJSON? = nil) throws -> Directory {
        try command(["type": .string("configure_agent"), "input": .object([
            "id": .string(agent.id), "name": .string(name), "description": .string(description),
            "color": .string((color ?? agent.identityColor).rawValue),
            "expected_directory_revision": directory.revision.map(RoomJSON.signedInteger) ?? .null,
            "expected_agent_revision": .signedInteger(agent.revision), "defaults": defaults ?? agent.defaults,
            "availability": .string(availability), "updated_at_ms": timestamp,
        ])])
    }
    func deleteRoom(id: String) throws { let _: RoomJSON = try command(["type": .string("delete_room"), "room_id": .string(id)]) }
    func deleteAgent(id: String) throws { let _: RoomJSON = try command(["type": .string("delete_agent"), "agent_id": .string(id)]) }
}

// MARK: - Platform Typealiases & Room Service Extensions

#if os(macOS)
typealias MacRoomParticipant = AppleRoomParticipant
typealias MacAgentRoomSnapshot = AppleAgentRoomSnapshot
typealias MacConversationRoomAssociation = AppleConversationRoomAssociation
typealias MacPersistentAgent = ApplePersistentAgent<MacCanonicalJSONValue>
typealias MacAgentDirectory = AppleAgentDirectory<MacCanonicalJSONValue>
typealias MacAgentRoomService = AppleAgentRoomService
#elseif os(iOS)
nonisolated enum IOSExpertMentionFailure: LocalizedError {
    case requiresRejoin
    var errorDescription: String? { String(localized: "experts.mention.rejoin_message") }
}

typealias IOSRoomParticipant = AppleRoomParticipant
typealias IOSConversationRoomAssociation = AppleConversationRoomAssociation
typealias IOSPersistentAgent = ApplePersistentAgent<AgentCoreJSONValue>
typealias IOSAgentDirectory = AppleAgentDirectory<AgentCoreJSONValue>
typealias IOSAgentRoomService = AppleAgentRoomService

extension AppleRoomParticipant {
    nonisolated func executionRevision() throws -> Int64 {
        guard let agentRevision, agentRevision >= 0 else { throw IOSExpertMentionFailure.requiresRejoin }
        return agentRevision
    }
}

nonisolated extension AppleAgentRoomService {
    func rejoinMention(agentID: String, expectedAgentRevision: Int64, conversationID: String) throws -> IOSConversationRoomAssociation {
        guard (try? roleTemplates().features.rejoin) == true else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "experts.configuration.unsupported"))
        }
        let agent = try validateMention(agentID: agentID, expectedAgentRevision: expectedAgentRevision)
        let association = try ensureForConversation(conversationID)
        _ = try rejoin(agent: agent, room: association.room)
        return try ensureForConversation(conversationID)
    }
    private func validateMention(agentID: String, expectedAgentRevision: Int64) throws -> IOSPersistentAgent {
        guard let agent = try directory().agents.first(where: { $0.id == agentID && $0.availability == "active" }),
              agent.revision == expectedAgentRevision else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "experts.mention.changed"))
        }
        return agent
    }
}
#endif

// MARK: - Unified Expert Configuration Adapter

extension AppleExpertConfigurationDraft {
    nonisolated init(defaults: RoomJSON) throws {
        guard case .object(let fields) = defaults else { throw RoomServiceError.invalidResponse }
        func optionalString(_ key: String) throws -> String? {
            switch fields[key] {
            case .string(let value): return value
            case .none, .null: return nil
            default: throw RoomServiceError.invalidResponse
            }
        }
        let allowedTools: [String]
        switch fields["allowedTools"] {
        case .array(let items): allowedTools = items.compactMap { if case .string(let s) = $0 { return s } else { return nil } }
        case .none, .null: allowedTools = []
        default: throw RoomServiceError.invalidResponse
        }
        let subagentCallable: Bool
        switch fields["subagentCallable"] {
        case .bool(let flag): subagentCallable = flag
        case .none, .null: subagentCallable = true
        default: throw RoomServiceError.invalidResponse
        }
        self.init(
            modelID: try optionalString("modelSelectionID"),
            templateID: try optionalString("selectedPromptTemplateID"),
            reasoningEffort: try optionalString("expertReasoningEffort"),
            systemPrompt: try optionalString("systemPrompt"),
            allowedTools: allowedTools,
            subagentCallable: subagentCallable
        )
        if case .array(let ids) = fields["toolsetIds"] {
            toolsetIDs = ids.compactMap { if case .string(let id) = $0 { return id } else { return nil } }
        }
        if let binding = fields["expertExecutor"], binding != .null {
            executor = try decodeRoomJSON(binding)
        }
    }
    nonisolated func hasSelectedModelOverride(in defaults: RoomJSON) -> Bool {
        guard !modelID.isEmpty, case .object(let fields) = defaults,
              case .object(let models) = fields["modelOverrides"],
              case .object(let overrides) = models[modelID] else { return false }
        return !overrides.isEmpty
    }
    nonisolated func applying(to defaults: RoomJSON, removingModelOverrides: Set<String> = []) throws -> RoomJSON {
        guard case .object(let fields) = defaults else { throw RoomServiceError.invalidResponse }
        var updated = try applying(
            to: fields, originalSelection: try Self(defaults: defaults),
            makeString: RoomJSON.string, makeStringArray: { .array($0.map(RoomJSON.string)) }, makeBool: RoomJSON.bool
        )
        if !removingModelOverrides.isEmpty, case .object(let models) = updated["modelOverrides"] {
            let remaining = models.filter { !removingModelOverrides.contains($0.key) }
            updated["modelOverrides"] = remaining.isEmpty ? nil : .object(remaining)
        }
        return .object(updated)
    }
}

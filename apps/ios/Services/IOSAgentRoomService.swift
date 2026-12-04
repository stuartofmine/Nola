// SPDX-License-Identifier: Apache-2.0
// Typed mobile adapter for canonical shared rooms. No client-owned member database.
import Foundation

nonisolated enum IOSExpertMentionFailure: LocalizedError {
    case requiresRejoin
    var errorDescription: String? { String(localized: "experts.mention.rejoin_message") }
}

nonisolated struct IOSRoomParticipant: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let agentID: String
    let agentRevision: Int64?
    func executionRevision() throws -> Int64 {
        guard let agentRevision, agentRevision >= 0 else { throw IOSExpertMentionFailure.requiresRejoin }
        return agentRevision
    }
    let displayName: String
    let description: String
    let contextConversationID: String
    let active: Bool

    enum CodingKeys: String, CodingKey {
        case id, active, description
        case agentID = "agent_id"
        case agentRevision = "agent_revision"
        case displayName = "display_name"
        case contextConversationID = "context_conversation_id"
    }
}

nonisolated struct IOSAgentRoom: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let title: String
    let participants: [IOSRoomParticipant]
}

nonisolated struct IOSAgentRoomSnapshot: Codable, Equatable, Sendable {
    let revision: Int64
    let room: IOSAgentRoom
}

/// Durable association with an ordinary conversation; reading never creates or executes.
nonisolated struct IOSConversationRoomAssociation: Codable, Equatable, Sendable {
    let conversationID: String
    let roomID: String
    let revision: Int64
    let room: IOSAgentRoomSnapshot
    enum CodingKeys: String, CodingKey {
        case conversationID = "conversation_id", roomID = "room_id", revision, room
    }
}

nonisolated struct IOSPersistentAgent: Codable, Identifiable, Sendable {
    let id: String
    let name: String
    let description: String
    let revision: Int64
    let availability: String
    let defaults: AgentCoreJSONValue
}

nonisolated struct IOSAgentDirectory: Codable, Sendable {
    let revision: Int64?
    let agents: [IOSPersistentAgent]
}

nonisolated struct IOSRoomSubmissionInput: Codable, Equatable, Sendable {
    let roomID: String
    let submissionID: String
    let expectedRoomRevision: Int64
    let text: String
    let participantID: String?
    let atMs: Int64
    var parentMessageID: String? = nil
    var conversationID: String? = nil
    enum CodingKeys: String, CodingKey {
        case roomID = "room_id", submissionID = "submission_id"
        case expectedRoomRevision = "expected_room_revision", text
        case participantID = "participant_id", atMs = "at_ms"
        case parentMessageID = "parent_message_id", conversationID = "conversation_id"
    }
}

nonisolated struct IOSRoomSubmission: Codable, Identifiable, Sendable {
    let revision: Int64
    let input: IOSRoomSubmissionInput
    let state: String
    let selectedParticipantID: String?
    let failureCode: String?
    let executionID: String?
    let terminal: AgentCoreJSONValue?
    let contextConversationID: String?
    var id: String { input.submissionID }
    enum CodingKeys: String, CodingKey {
        case revision, input, state, contextConversationID = "context_conversation_id"
        case selectedParticipantID = "selected_participant_id"
        case failureCode = "failure_code"
        case executionID = "execution_id"
        case terminal
    }
}

/// The closure reaches the same receipt-admitted Application runtime used by
/// ordinary conversation commands, preserving atomic creation and replay.
nonisolated final class IOSAgentRoomService: Sendable {
    struct ExecutionIntent: Codable, Equatable, Sendable {
        let execution_id: String
        let envelope: Envelope
        enum Envelope: Codable, Equatable, Sendable {
            struct Native: Codable, Equatable, Sendable {
                let kind: String
                let platform: String
                let conversation_configuration_revision: Int64
                let model_profile_id: String
                let model_profile_revision: Int64
                let expected_parent_message_id: String?
                let text: String
            }
            struct RemoteHost: Codable, Equatable, Sendable {
                let kind: String
                let identity: IOSRemoteSubmissionIdentity
                let request_digest: String
            }
            case native(Native)
            case remoteHost(RemoteHost)
            var native: Native? { if case .native(let value) = self { value } else { nil } }
            init(kind: String, platform: String, conversation_configuration_revision: Int64,
                 model_profile_id: String, model_profile_revision: Int64, expected_parent_message_id: String?, text: String) {
                self = .native(.init(kind: kind, platform: platform,
                    conversation_configuration_revision: conversation_configuration_revision,
                    model_profile_id: model_profile_id, model_profile_revision: model_profile_revision,
                    expected_parent_message_id: expected_parent_message_id, text: text))
            }
            private enum CodingKeys: String, CodingKey { case kind }
            init(from decoder: Decoder) throws {
                let container = try decoder.container(keyedBy: CodingKeys.self)
                switch try container.decode(String.self, forKey: .kind) {
                case "native": self = .native(try Native(from: decoder))
                case "remote_host": self = .remoteHost(try RemoteHost(from: decoder))
                default: throw DecodingError.dataCorruptedError(forKey: .kind, in: container,
                    debugDescription: "Unsupported Room execution envelope")
                }
            }
            func encode(to encoder: Encoder) throws {
                switch self {
                case .native(let value): try value.encode(to: encoder)
                case .remoteHost(let value): try value.encode(to: encoder)
                }
            }
        }
    }
    func executionIntent(_ submission: IOSRoomSubmission) throws -> ExecutionIntent? {
        try command(["type": .string("execution_intent"), "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id)])
    }
    func prepareExecution(_ submission: IOSRoomSubmission, intent: ExecutionIntent) throws -> IOSRoomSubmission {
        let value = try JSONDecoder().decode(AgentCoreJSONValue.self, from: JSONEncoder().encode(intent))
        return try command(["type": .string("prepare_execution"), "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id), "expected_revision": .signedInteger(submission.revision),
            "intent": value, "at_ms": timestamp])
    }
    func executionExists(contextID: String, executionID: String) throws -> Bool {
        let result = try execute(.object(["type": .string("load_exact_run_invocation"),
            "conversation_id": .string(contextID), "expected_run_id": .string(executionID),
            "assistant_message_id": .string(executionID + ":assistant")]))
        guard result != .null else { return false }
        guard case .object(let fields) = result,
              fields["conversation_id"] == .string(contextID), fields["run_id"] == .string(executionID),
              fields["assistant_message_id"] == .string(executionID + ":assistant") else {
            throw IOSApplicationRuntimeError.rejected("Execution ownership mismatch")
        }
        return true
    }
    struct ExecutionClaim: Decodable, Sendable {
        let submission: IOSRoomSubmission
        let dispatchPermitted: Bool
        enum CodingKeys: String, CodingKey {
            case submission
            case dispatchPermitted = "dispatch_permitted"
        }
    }

    func claimExecution(_ submission: IOSRoomSubmission) throws -> ExecutionClaim {
        try command(["type": .string("claim_execution"),
            "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id),
            "expected_revision": .signedInteger(submission.revision),
            "at_ms": timestamp])
    }

    func observeExecution(_ submission: IOSRoomSubmission) throws -> IOSRoomSubmission {
        guard submission.executionID != nil else {
            throw IOSApplicationRuntimeError.rejected("Missing execution identity")
        }
        return try command(["type": .string("reconcile_execution"),
            "room_id": .string(submission.input.roomID), "submission_id": .string(submission.id),
            "at_ms": timestamp])
    }

    func reconcileRouting(_ submission: IOSRoomSubmission, sourceHostID: String? = nil) throws -> IOSRoomSubmission? {
        let value=try execute(.object(["type": .string("reconcile_room_routing"),
            "room_id": .string(submission.input.roomID), "submission_id": .string(submission.id),
            "source_host_id": sourceHostID.map(AgentCoreJSONValue.string) ?? .null, "at_ms": timestamp]))
        if value == .null {return nil}
        return try JSONDecoder().decode(IOSRoomSubmission.self,from:JSONEncoder().encode(value))
    }

    func selectRecipient(_ submission: IOSRoomSubmission, participantID: String) throws -> IOSRoomSubmission {
        try command(["type": .string("select_recipient"), "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id), "expected_revision": .signedInteger(submission.revision),
            "participant_id": .string(participantID), "at_ms": timestamp])
    }

    func failRouting(_ submission: IOSRoomSubmission) throws -> IOSRoomSubmission {
        try command(["type": .string("fail_submission"), "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id), "expected_revision": .signedInteger(submission.revision),
            "code": .string("routing_failed"), "at_ms": timestamp])
    }

    func cancelPending(_ submission: IOSRoomSubmission) throws -> IOSRoomSubmission {
        try command(["type": .string("cancel_pending"), "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id), "expected_revision": .signedInteger(submission.revision),
            "at_ms": timestamp])
    }
    private let execute: @Sendable (AgentCoreJSONValue) throws -> AgentCoreJSONValue
    private let expertHost: (@Sendable (AppleExpertHostOperation<AgentCoreJSONValue>) throws -> AgentCoreJSONValue)?
    private let admitExpert: (@Sendable (AppleAdmitExpertConversationMessage) throws -> AppleExpertMessageManifest<AgentCoreJSONValue>)?

    init(execute: @escaping @Sendable (AgentCoreJSONValue) throws -> AgentCoreJSONValue,
         expertHost: (@Sendable (AppleExpertHostOperation<AgentCoreJSONValue>) throws -> AgentCoreJSONValue)? = nil,
         admitExpert: (@Sendable (AppleAdmitExpertConversationMessage) throws -> AppleExpertMessageManifest<AgentCoreJSONValue>)? = nil) {
        self.execute = execute
        self.expertHost = expertHost
        self.admitExpert = admitExpert
    }

    convenience init(runtime: IOSApplicationRuntime) {
        self.init(execute: { try runtime.executeAgentCommand($0) },
            expertHost: { try runtime.expertHostOperation($0) }, admitExpert: { try runtime.admitExpertMessage($0) })
    }

    private func command<Result: Decodable>(_ value: [String: AgentCoreJSONValue]) throws -> Result {
        let result = try execute(.object(["type": .string("agent_room"), "command": .object(value)]))
        return try JSONDecoder().decode(Result.self, from: JSONEncoder().encode(result))
    }

    func childHistory(conversationID: String, childID: String, beforeOrdinal: Int64? = nil) throws -> AppleExpertChildHistory<IOSConversationProjectionWindowV1> {
        let result: AppleExpertChildHistory<IOSConversationProjectionWindowV1> = try command([
            "type": .string("child_history"), "conversation_id": .string(conversationID),
            "child_conversation_id": .string(childID), "before_ordinal": beforeOrdinal.map(AgentCoreJSONValue.signedInteger) ?? .null,
            "limit": .signedInteger(80), "content_byte_limit": .signedInteger(262_144)])
        try result.validate(parentID: conversationID, childID: childID)
        guard result.window.projection.conversationID == childID else { throw IOSApplicationRuntimeError.invalidResponse }
        if result.window.hasMore {
            guard let next = result.window.beforeOrdinal, beforeOrdinal.map({ next < $0 }) ?? true else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
        }
        return result
    }

    func peerExchanges(conversationID: String, limit: Int = 100, offset: Int = 0) throws -> AppleExpertPeerExchanges {
        let result: AppleExpertPeerExchanges = try command(["type": .string("peer_exchanges"),
            "conversation_id": .string(conversationID), "limit": .signedInteger(Int64(limit)),
            "offset": .signedInteger(Int64(offset))])
        try result.validate(parentID: conversationID, offset: offset)
        return result
    }

    func childConversations(conversationID: String, limit: Int = 30, offset: Int = 0) throws -> AppleExpertChildConversations {
        let result: AppleExpertChildConversations = try command(["type": .string("child_conversations"),
            "conversation_id": .string(conversationID), "limit": .signedInteger(Int64(limit)),
            "offset": .signedInteger(Int64(offset))])
        try result.validate(parentID: conversationID, offset: offset)
        return result
    }

    struct UserMessageAdmission: Codable, Equatable, Sendable {
        let conversationID: String
        let messageID: String
        let text: String
        let createdAtMs: Int64
        enum CodingKeys: String, CodingKey {
            case conversationID = "conversation_id", messageID = "message_id", text
            case createdAtMs = "created_at_ms"
        }
    }

    func expertManifest(conversationID: String, messageID: String) throws -> AppleExpertMessageManifest<AgentCoreJSONValue>? {
        guard let expertHost else { throw IOSApplicationRuntimeError.applicationUnavailable }
        let value = try expertHost(.loadManifest(conversationID: conversationID, messageID: messageID, authority: .local()))
        if value == .null { return nil }
        let manifest = try JSONDecoder().decode(AppleExpertMessageManifest<AgentCoreJSONValue>.self, from: JSONEncoder().encode(value))
        guard manifest.version == 1, manifest.input.conversation_id == conversationID,
              manifest.input.user_message_id == messageID,
              manifest.entries.map(\.participant) == manifest.input.selected_participants,
              Set(manifest.entries.map(\.child_submission_id)).count == manifest.entries.count else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return manifest
    }

    func canonicalConversation(_ id: String) throws -> IOSCanonicalConversation? {
        let value = try execute(.object(["type": .string("load_conversation"), "conversation_id": .string(id)]))
        if value == .null { return nil }
        return try JSONDecoder().decode(IOSCanonicalConversation.self, from: JSONEncoder().encode(value))
    }

    func admitExperts(_ input: AppleAdmitExpertConversationMessage) throws -> AppleExpertMessageManifest<AgentCoreJSONValue> {
        guard let admitExpert else { throw IOSApplicationRuntimeError.applicationUnavailable }
        let manifest = try admitExpert(input)
        guard manifest.version == 1, manifest.input == input,
              manifest.entries.map(\.participant) == input.selected_participants else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return manifest
    }

    func forConversation(_ conversationID: String) throws -> IOSConversationRoomAssociation? {
        let association: IOSConversationRoomAssociation? = try command([
            "type": .string("for_conversation"), "conversation_id": .string(conversationID)])
        if let association { try validate(association, conversationID: conversationID) }
        return association
    }

    func ensureForConversation(_ conversationID: String) throws -> IOSConversationRoomAssociation {
        let association: IOSConversationRoomAssociation = try command([
            "type": .string("ensure_for_conversation"), "conversation_id": .string(conversationID),
            "at_ms": timestamp])
        try validate(association, conversationID: conversationID)
        return association
    }

    private func validate(_ association: IOSConversationRoomAssociation, conversationID: String) throws {
        guard association.conversationID == conversationID,
              association.roomID == association.room.room.id else {
            throw IOSApplicationRuntimeError.rejected("Expert conversation association ownership mismatch")
        }
    }

    /// Only the stored participant matching both receipt identities may label a reply.
    static func sender(for receipt: IOSRoomSubmission,
                       association: IOSConversationRoomAssociation) -> IOSRoomParticipant? {
        guard receipt.input.roomID == association.roomID,
              receipt.input.conversationID == association.conversationID,
              receipt.input.parentMessageID?.isEmpty == false,
              let participantID = receipt.selectedParticipantID,
              let contextID = receipt.contextConversationID else { return nil }
        return association.room.room.participants.first {
            $0.id == participantID && $0.contextConversationID == contextID
        }
    }

    func roleTemplates() throws -> AppleExpertRoleTemplateCatalog {
        try command(["type": .string("role_templates")])
    }

    /// Mention admission uses the candidate's observed revision and stable ID.
    /// Directory names never route a join; archive/update races are rejected.
    func joinMention(agentID: String, expectedAgentRevision: Int64, conversationID: String) throws -> IOSConversationRoomAssociation {
        let agent = try validateMention(agentID: agentID, expectedAgentRevision: expectedAgentRevision)
        let association = try ensureForConversation(conversationID)
        if let active = association.room.room.participants.first(where: { $0.agentID == agentID && $0.active }) {
            if active.agentRevision != expectedAgentRevision {
                guard (try? roleTemplates().features.rejoin) == true else {
                    throw IOSApplicationRuntimeError.rejected(String(localized: "experts.configuration.unsupported"))
                }
                throw IOSExpertMentionFailure.requiresRejoin
            }
            return association
        }
        _ = try join(agent: agent, room: association.room)
        return try ensureForConversation(conversationID)
    }

    /// Invoked only after the user explicitly confirms replacing the active
    /// participant with the latest observed expert configuration.
    func rejoinMention(agentID: String, expectedAgentRevision: Int64, conversationID: String) throws -> IOSConversationRoomAssociation {
        guard (try? roleTemplates().features.rejoin) == true else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "experts.configuration.unsupported"))
        }
        let agent = try validateMention(agentID: agentID, expectedAgentRevision: expectedAgentRevision)
        let association = try ensureForConversation(conversationID)
        let _: IOSAgentRoomSnapshot = try command(["type": .string("rejoin"), "input": .object([
            "room_id": .string(association.roomID), "expected_room_revision": .signedInteger(association.room.revision),
            "agent_id": .string(agent.id), "expected_agent_revision": .signedInteger(agent.revision), "at_ms": timestamp
        ])])
        return try ensureForConversation(conversationID)
    }

    func validateMention(agentID: String, expectedAgentRevision: Int64) throws -> IOSPersistentAgent {
        guard let agent = try directory().agents.first(where: { $0.id == agentID && $0.availability == "active" }),
              agent.revision == expectedAgentRevision else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "experts.mention.changed"))
        }
        return agent
    }

    func directory() throws -> IOSAgentDirectory {
        try command(["type": .string("directory")])
    }

    func submit(_ input: IOSRoomSubmissionInput) throws -> IOSRoomSubmission {
        guard (input.parentMessageID == nil) == (input.conversationID == nil),
              input.parentMessageID.map({ !$0.isEmpty }) ?? true,
              input.conversationID.map({ !$0.isEmpty }) ?? true else {
            throw IOSApplicationRuntimeError.rejected("Expert submission requires both conversation and parent message identities")
        }
        let value = try JSONDecoder().decode(AgentCoreJSONValue.self, from: JSONEncoder().encode(input))
        return try command(["type": .string("submit"), "input": value])
    }

    func submission(roomID: String, submissionID: String) throws -> IOSRoomSubmission? {
        try command(["type": .string("submission"), "room_id": .string(roomID), "submission_id": .string(submissionID)])
    }

    func submissions(roomID: String, limit: Int = 100, offset: Int = 0) throws -> [IOSRoomSubmission] {
        try command(["type": .string("submissions"), "room_id": .string(roomID),
                     "limit": .signedInteger(Int64(limit)), "offset": .signedInteger(Int64(offset))])
    }

    struct ExpertAdmissionDraft: Codable {
        let conversationID: String
        let input: UserMessageAdmission?
        let expertIDs: [String]
        var plan: AppleAdmitExpertConversationMessage? = nil
        var expertRevisions: [String: Int64]? = nil
    }

    func loadExpertAdmission(conversationID: String) throws -> (ExpertAdmissionDraft, Int64)? {
        let value = try execute(.object(["type": .string("get_product_setting"),
            "key": .string("apple.chat.expert-admission/" + conversationID)]))
        if value == .null { return nil }
        let setting = try JSONDecoder().decode(IOSCanonicalProductSetting.self, from: JSONEncoder().encode(value))
        let draft = try JSONDecoder().decode(ExpertAdmissionDraft.self, from: Data(setting.valueJSON.utf8))
        guard Set(draft.expertRevisions?.keys.map { $0 } ?? []).isSubset(of: Set(draft.expertIDs)),
              draft.conversationID == conversationID,
              draft.input.map({ $0.conversationID == conversationID }) ?? true,
              draft.plan.map({ plan in
                  plan.conversation_id == conversationID && plan.user_message_id == draft.input?.messageID
                    && plan.text == draft.input?.text && Set(plan.selected_participants.map(\.agent_id)) == Set(draft.expertIDs)
              }) ?? true else {
            throw IOSApplicationRuntimeError.rejected("Expert admission draft ownership mismatch")
        }
        return (draft, setting.revision)
    }

    func saveExpertAdmission(_ draft: ExpertAdmissionDraft, expectedRevision: Int64?) throws -> Int64 {
        let data = try JSONEncoder().encode(draft)
        let result = try execute(.object(["type": .string("put_product_setting_checked"),
            "key": .string("apple.chat.expert-admission/" + draft.conversationID),
            "value_json": .string(String(decoding: data, as: UTF8.self)),
            "expected_revision": expectedRevision.map { .signedInteger($0) } ?? .null,
            "updated_at_ms": timestamp]))
        return try JSONDecoder().decode(IOSCanonicalProductSetting.self, from: JSONEncoder().encode(result)).revision
    }

    private struct StoredDraft: Codable {
        let format: Int
        let roomID: String
        let draft: IOSRoomDraft
        let pending: [IOSRoomSubmissionWorkspace.Pending]
    }

    func loadDraft(roomID: String) throws -> (draft: IOSRoomDraft, pending: [IOSRoomSubmissionWorkspace.Pending], revision: Int64)? {
        let value = try execute(.object(["type": .string("get_product_setting"),
            "key": .string("apple.room.draft/" + roomID)]))
        if value == .null { return nil }
        let setting = try JSONDecoder().decode(IOSCanonicalProductSetting.self, from: JSONEncoder().encode(value))
        let stored = try JSONDecoder().decode(StoredDraft.self, from: Data(setting.valueJSON.utf8))
        guard stored.format == 1, stored.roomID == roomID else {
            throw IOSApplicationRuntimeError.rejected("Unsupported room draft format or owner")
        }
        guard stored.pending.allSatisfy({ $0.input.roomID == roomID }) else {
            throw IOSApplicationRuntimeError.rejected("Room submission draft ownership mismatch")
        }
        return (stored.draft, stored.pending, setting.revision)
    }

    func saveDraft(_ draft: IOSRoomDraft, pending: [IOSRoomSubmissionWorkspace.Pending], roomID: String, expectedRevision: Int64?) throws -> Int64 {
        let data = try JSONEncoder().encode(StoredDraft(format: 1, roomID: roomID, draft: draft, pending: pending))
        let result = try execute(.object(["type": .string("put_product_setting_checked"),
            "key": .string("apple.room.draft/" + roomID),
            "value_json": .string(String(decoding: data, as: UTF8.self)),
            "expected_revision": expectedRevision.map { .signedInteger($0) } ?? .null,
            "updated_at_ms": timestamp]))
        return try JSONDecoder().decode(IOSCanonicalProductSetting.self, from: JSONEncoder().encode(result)).revision
    }

    func list(limit: Int = 50, offset: Int = 0) throws -> [IOSAgentRoomSnapshot] {
        try command(["type": .string("list"), "limit": .signedInteger(Int64(limit)), "offset": .signedInteger(Int64(offset))])
    }

    func load(id: String) throws -> IOSAgentRoomSnapshot? {
        try command(["type": .string("read"), "room_id": .string(id)])
    }

    func create(title: String) throws -> IOSAgentRoomSnapshot {
        try command(["type": .string("create"), "title": .string(title), "at_ms": timestamp])
    }

    func join(agent: IOSPersistentAgent, room: IOSAgentRoomSnapshot) throws -> IOSAgentRoomSnapshot {
        try command(["type": .string("join"), "input": .object([
            "room_id": .string(room.room.id), "expected_room_revision": .signedInteger(room.revision),
            "agent_id": .string(agent.id), "expected_agent_revision": .signedInteger(agent.revision),
            "at_ms": timestamp
        ])])
    }

    func deactivate(participantID: String, room: IOSAgentRoomSnapshot) throws -> IOSAgentRoomSnapshot {
        try command(["type": .string("deactivate"), "room_id": .string(room.room.id),
            "participant_id": .string(participantID), "expected_revision": .signedInteger(room.revision),
            "at_ms": timestamp])
    }

    func createAgent(id: String = UUID().uuidString.lowercased(), name: String, description: String, defaults: AgentCoreJSONValue, directory: IOSAgentDirectory) throws -> IOSAgentDirectory {
        try command(["type": .string("configure_agent"), "input": .object([
            "id": .string(id), "name": .string(name), "description": .string(description),
            "expected_directory_revision": directory.revision.map { .signedInteger($0) } ?? .null,
            "expected_agent_revision": .null, "defaults": defaults,
            "availability": .string("active"), "updated_at_ms": timestamp
        ])])
    }

    func updateAgent(_ agent: IOSPersistentAgent, name: String, description: String,
                     availability: String, directory: IOSAgentDirectory,
                     defaults: AgentCoreJSONValue? = nil) throws -> IOSAgentDirectory {
        try command(["type": .string("configure_agent"), "input": .object([
            "id": .string(agent.id), "name": .string(name), "description": .string(description),
            "expected_directory_revision": directory.revision.map { .signedInteger($0) } ?? .null,
            "expected_agent_revision": .signedInteger(agent.revision), "defaults": defaults ?? agent.defaults,
            "availability": .string(availability), "updated_at_ms": timestamp
        ])])
    }

    func deleteRoom(id: String) throws {
        let _: AgentCoreJSONValue = try command(["type": .string("delete_room"), "room_id": .string(id)])
    }

    func deleteAgent(id: String) throws {
        let _: AgentCoreJSONValue = try command(["type": .string("delete_agent"), "agent_id": .string(id)])
    }

    private var timestamp: AgentCoreJSONValue { .signedInteger(Int64(Date().timeIntervalSince1970 * 1000)) }
}

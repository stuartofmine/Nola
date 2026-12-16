// SPDX-License-Identifier: Apache-2.0
// Transport and ownership checks for the Core agent_room commands.
import Foundation

#if os(iOS)
typealias RoomJSON = AgentCoreJSONValue
typealias RoomServiceError = IOSApplicationRuntimeError
typealias RoomHistoryWindow = IOSConversationProjectionWindowV1
private typealias RoomSetting = IOSCanonicalProductSetting
#else
typealias RoomJSON = MacCanonicalJSONValue
typealias RoomServiceError = MacApplicationPortError
typealias RoomHistoryWindow = MacCanonicalConversationWindow
private typealias RoomSetting = MacCanonicalProductSetting
#endif

nonisolated final class AppleAgentRoomService: Sendable {
    typealias Submission = AppleRoomSubmission<RoomJSON>
    typealias Agent = ApplePersistentAgent<RoomJSON>
    typealias Directory = AppleAgentDirectory<RoomJSON>
    let execute: @Sendable (RoomJSON) throws -> RoomJSON
    let expertHost: @Sendable (AppleExpertHostOperation<RoomJSON>) throws -> RoomJSON
    #if os(iOS)
    let admitExpert: (@Sendable (AppleAdmitExpertConversationMessage) throws -> AppleExpertMessageManifest<RoomJSON>)?

    init(execute: @escaping @Sendable (RoomJSON) throws -> RoomJSON,
         expertHost: (@Sendable (AppleExpertHostOperation<RoomJSON>) throws -> RoomJSON)? = nil,
         admitExpert: (@Sendable (AppleAdmitExpertConversationMessage) throws -> AppleExpertMessageManifest<RoomJSON>)? = nil) {
        self.execute = execute
        self.expertHost = expertHost ?? { _ in throw RoomServiceError.applicationUnavailable }
        self.admitExpert = admitExpert
    }

    convenience init(runtime: IOSApplicationRuntime) {
        self.init(execute: { try runtime.executeAgentCommand($0) },
            expertHost: { try runtime.expertHostOperation($0) }, admitExpert: { try runtime.admitExpertMessage($0) })
    }
    #else
    let resumeExpertAdmission: @Sendable (AppleAdmitExpertConversationMessage) throws -> AppleExpertMessageManifest<RoomJSON>?

    init(execute: @escaping @Sendable (RoomJSON) throws -> RoomJSON,
         expertHost: @escaping @Sendable (AppleExpertHostOperation<RoomJSON>) throws -> RoomJSON = { _ in throw RoomServiceError.serviceUnavailable },
         resumeExpertAdmission: @escaping @Sendable (AppleAdmitExpertConversationMessage) throws -> AppleExpertMessageManifest<RoomJSON>? = { _ in nil }) {
        self.execute = execute
        self.expertHost = expertHost
        self.resumeExpertAdmission = resumeExpertAdmission
    }

    convenience init(runtime: MacApplicationPort) {
        self.init(execute: { try runtime.executeAgentRoomEnvelope($0) }, expertHost: { try runtime.executeExpertHost($0) }, resumeExpertAdmission: { try runtime.resumePendingExpertAdmission($0) })
    }
    #endif

    func command<Result: Decodable>(_ value: [String: RoomJSON]) throws -> Result {
        let result = try execute(.object(["type": .string("agent_room"), "command": .object(value)]))
        return try JSONDecoder().decode(Result.self, from: JSONEncoder().encode(result))
    }

    typealias ExecutionIntent = AppleRoomExecutionIntent
    func executionIntent(_ submission: Submission) throws -> ExecutionIntent? {
        try command(["type": .string("execution_intent"), "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id)])
    }
    func prepareExecution(_ submission: Submission, intent: ExecutionIntent) throws -> Submission {
        let value = try JSONDecoder().decode(RoomJSON.self, from: JSONEncoder().encode(intent))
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
            throw RoomServiceError.rejected("Execution ownership mismatch")
        }
        return true
    }
    typealias ExecutionClaim = AppleRoomExecutionClaim<RoomJSON>

    func claimExecution(_ submission: Submission) throws -> ExecutionClaim {
        try command(["type": .string("claim_execution"),
            "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id),
            "expected_revision": .signedInteger(submission.revision),
            "at_ms": timestamp])
    }

    func observeExecution(_ submission: Submission) throws -> Submission {
        guard submission.executionID != nil else {
            throw RoomServiceError.rejected("Missing execution identity")
        }
        return try command(["type": .string("reconcile_execution"),
            "room_id": .string(submission.input.roomID), "submission_id": .string(submission.id),
            "at_ms": timestamp])
    }

    func reconcileRouting(_ submission: Submission, sourceHostID: String? = nil) throws -> Submission? {
        let value=try execute(.object(["type": .string("reconcile_room_routing"),
            "room_id": .string(submission.input.roomID), "submission_id": .string(submission.id),
            "source_host_id": sourceHostID.map(RoomJSON.string) ?? .null, "at_ms": timestamp]))
        if value == .null {return nil}
        return try JSONDecoder().decode(Submission.self,from:JSONEncoder().encode(value))
    }

    func selectRecipient(_ submission: Submission, participantID: String) throws -> Submission {
        try command(["type": .string("select_recipient"), "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id), "expected_revision": .signedInteger(submission.revision),
            "participant_id": .string(participantID), "at_ms": timestamp])
    }

    func failRouting(_ submission: Submission) throws -> Submission {
        try command(["type": .string("fail_submission"), "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id), "expected_revision": .signedInteger(submission.revision),
            "code": .string("routing_failed"), "at_ms": timestamp])
    }

    func cancelPending(_ submission: Submission) throws -> Submission {
        try command(["type": .string("cancel_pending"), "room_id": .string(submission.input.roomID),
            "submission_id": .string(submission.id), "expected_revision": .signedInteger(submission.revision),
            "at_ms": timestamp])
    }

    func childHistory(conversationID: String, childID: String, beforeOrdinal: Int64? = nil) throws -> AppleExpertChildHistory<RoomHistoryWindow> {
        let result: AppleExpertChildHistory<RoomHistoryWindow> = try command([
            "type": .string("child_history"), "conversation_id": .string(conversationID),
            "child_conversation_id": .string(childID), "before_ordinal": beforeOrdinal.map(RoomJSON.signedInteger) ?? .null,
            "limit": .signedInteger(80), "content_byte_limit": .signedInteger(262_144)])
        try result.validate(parentID: conversationID, childID: childID)
        guard result.window.projection.conversationID == childID else { throw RoomServiceError.invalidResponse }
        if result.window.hasMore {
            guard !result.window.projection.messages.isEmpty, let next = result.window.beforeOrdinal, beforeOrdinal.map({ next < $0 }) ?? true else {
                throw RoomServiceError.invalidResponse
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

    func expertManifest(conversationID: String, messageID: String) throws -> AppleExpertMessageManifest<RoomJSON>? {
        let value = try expertHost(.loadManifest(conversationID: conversationID, messageID: messageID, authority: .local()))
        if value == .null { return nil }
        let manifest = try JSONDecoder().decode(AppleExpertMessageManifest<RoomJSON>.self, from: JSONEncoder().encode(value))
        guard manifest.version == 1, manifest.input.conversation_id == conversationID,
              manifest.input.user_message_id == messageID,
              manifest.entries.map(\.participant) == manifest.input.selected_participants,
              Set(manifest.entries.map(\.child_submission_id)).count == manifest.entries.count else {
            throw RoomServiceError.invalidResponse
        }
        return manifest
    }

    func forConversation(_ conversationID: String) throws -> AppleConversationRoomAssociation? {
        let association: AppleConversationRoomAssociation? = try command([
            "type": .string("for_conversation"), "conversation_id": .string(conversationID)])
        if let association { try Self.validate(association, conversationID: conversationID) }
        return association
    }

    func ensureForConversation(_ conversationID: String) throws -> AppleConversationRoomAssociation {
        let association: AppleConversationRoomAssociation = try command([
            "type": .string("ensure_for_conversation"), "conversation_id": .string(conversationID),
            "at_ms": timestamp])
        try Self.validate(association, conversationID: conversationID)
        return association
    }

    static func validate(_ association: AppleConversationRoomAssociation, conversationID: String) throws {
        guard !conversationID.isEmpty, association.conversationID == conversationID, !association.roomID.isEmpty,
              association.roomID == association.room.room.id else {
            throw RoomServiceError.rejected("Expert conversation association ownership mismatch")
        }
    }

    /// Only the stored participant matching both receipt identities may label a reply.
    static func sender(for receipt: Submission,
                       association: AppleConversationRoomAssociation) -> AppleRoomParticipant? {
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

    func directory() throws -> Directory {
        try command(["type": .string("directory")])
    }

    func submit(_ input: AppleRoomSubmissionInput) throws -> Submission {
        guard (input.parentMessageID == nil) == (input.conversationID == nil),
              input.parentMessageID.map({ !$0.isEmpty }) ?? true,
              input.conversationID.map({ !$0.isEmpty }) ?? true else {
            throw RoomServiceError.rejected("Expert submission requires both conversation and parent message identities")
        }
        let value = try JSONDecoder().decode(RoomJSON.self, from: JSONEncoder().encode(input))
        return try command(["type": .string("submit"), "input": value])
    }

    func submission(roomID: String, submissionID: String) throws -> Submission? {
        try command(["type": .string("submission"), "room_id": .string(roomID), "submission_id": .string(submissionID)])
    }

    func submissions(roomID: String, limit: Int = 100, offset: Int = 0) throws -> [Submission] {
        try command(["type": .string("submissions"), "room_id": .string(roomID),
                     "limit": .signedInteger(Int64(limit)), "offset": .signedInteger(Int64(offset))])
    }

    private struct StoredDraft: Codable {
        let format: Int
        let roomID: String
        let draft: AppleRoomDraft
        let pending: [ApplePendingRoomSubmission]
    }

    func loadDraft(roomID: String) throws -> (draft: AppleRoomDraft, pending: [ApplePendingRoomSubmission], revision: Int64)? {
        let value = try execute(.object(["type": .string("get_product_setting"),
            "key": .string("apple.room.draft/" + roomID)]))
        if value == .null { return nil }
        let setting = try JSONDecoder().decode(RoomSetting.self, from: JSONEncoder().encode(value))
        let stored = try JSONDecoder().decode(StoredDraft.self, from: Data(setting.valueJSON.utf8))
        guard stored.format == 1, stored.roomID == roomID else {
            throw RoomServiceError.rejected("Unsupported room draft format or owner")
        }
        guard stored.pending.allSatisfy({ $0.input.roomID == roomID }) else {
            throw RoomServiceError.rejected("Room submission draft ownership mismatch")
        }
        return (stored.draft, stored.pending, setting.revision)
    }

    func saveDraft(_ draft: AppleRoomDraft, pending: [ApplePendingRoomSubmission], roomID: String, expectedRevision: Int64?) throws -> Int64 {
        let data = try JSONEncoder().encode(StoredDraft(format: 1, roomID: roomID, draft: draft, pending: pending))
        let result = try execute(.object(["type": .string("put_product_setting_checked"),
            "key": .string("apple.room.draft/" + roomID),
            "value_json": .string(String(decoding: data, as: UTF8.self)),
            "expected_revision": expectedRevision.map { .signedInteger($0) } ?? .null,
            "updated_at_ms": timestamp]))
        return try JSONDecoder().decode(RoomSetting.self, from: JSONEncoder().encode(result)).revision
    }

    func list(limit: Int = 50, offset: Int = 0) throws -> [AppleAgentRoomSnapshot] {
        try command(["type": .string("list"), "limit": .signedInteger(Int64(limit)), "offset": .signedInteger(Int64(offset))])
    }

    func load(id: String) throws -> AppleAgentRoomSnapshot? {
        try command(["type": .string("read"), "room_id": .string(id)])
    }

    func create(title: String) throws -> AppleAgentRoomSnapshot {
        try command(["type": .string("create"), "title": .string(title), "at_ms": timestamp])
    }

    func rejoin(agent: Agent, room: AppleAgentRoomSnapshot) throws -> AppleAgentRoomSnapshot {
        try command(["type": .string("rejoin"), "input": .object([
            "room_id": .string(room.room.id), "expected_room_revision": .signedInteger(room.revision),
            "agent_id": .string(agent.id), "expected_agent_revision": .signedInteger(agent.revision), "at_ms": timestamp
        ])])
    }

    func join(agent: Agent, room: AppleAgentRoomSnapshot) throws -> AppleAgentRoomSnapshot {
        try command(["type": .string("join"), "input": .object([
            "room_id": .string(room.room.id), "expected_room_revision": .signedInteger(room.revision),
            "agent_id": .string(agent.id), "expected_agent_revision": .signedInteger(agent.revision),
            "at_ms": timestamp
        ])])
    }

    func deactivate(participantID: String, room: AppleAgentRoomSnapshot) throws -> AppleAgentRoomSnapshot {
        try command(["type": .string("deactivate"), "room_id": .string(room.room.id),
            "participant_id": .string(participantID), "expected_revision": .signedInteger(room.revision),
            "at_ms": timestamp])
    }

    func createAgent(id: String = UUID().uuidString.lowercased(), name: String, description: String, defaults: RoomJSON, directory: Directory) throws -> Directory {
        try command(["type": .string("configure_agent"), "input": .object([
            "id": .string(id), "name": .string(name), "description": .string(description),
            "expected_directory_revision": directory.revision.map { .signedInteger($0) } ?? .null,
            "expected_agent_revision": .null, "defaults": defaults,
            "availability": .string("active"), "updated_at_ms": timestamp
        ])])
    }

    func updateAgent(_ agent: Agent, name: String, description: String,
                     availability: String, directory: Directory,
                     defaults: RoomJSON? = nil) throws -> Directory {
        try command(["type": .string("configure_agent"), "input": .object([
            "id": .string(agent.id), "name": .string(name), "description": .string(description),
            "expected_directory_revision": directory.revision.map { .signedInteger($0) } ?? .null,
            "expected_agent_revision": .signedInteger(agent.revision), "defaults": defaults ?? agent.defaults,
            "availability": .string(availability), "updated_at_ms": timestamp
        ])])
    }

    func deleteRoom(id: String) throws {
        let _: RoomJSON = try command(["type": .string("delete_room"), "room_id": .string(id)])
    }

    func deleteAgent(id: String) throws {
        let _: RoomJSON = try command(["type": .string("delete_agent"), "agent_id": .string(id)])
    }

    var timestamp: RoomJSON { .signedInteger(Int64(Date().timeIntervalSince1970 * 1000)) }
}

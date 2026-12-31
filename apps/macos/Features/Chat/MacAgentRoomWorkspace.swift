// SPDX-License-Identifier: AGPL-3.0-only
// The expert directory and the experts of the open conversation. Core runs the experts.
import Foundation
import Combine

@MainActor final class MacAgentRoomWorkspace: ObservableObject {
    let service: MacAgentRoomService
    @Published var directory: [MacPersistentAgent] = []
    @Published var directoryError: String?
    @Published private(set) var conversationAssociation: MacConversationRoomAssociation?
    private var restoreEpoch: UInt64 = 0
    var agentReasoningEfforts: (@MainActor (String) throws -> [String])?
    var agentModelOptions: (@MainActor () throws -> [MacChatModelOption])?
    var requiresMainSource = false
    @Published private(set) var mainSourceReady = false
    var mainCommand: (@MainActor (String?, MacCanonicalJSONValue) async throws -> MacCanonicalJSONValue)? {
        didSet { mainSourceReady = mainCommand != nil }
    }
    var mainIsRemote: (@MainActor () -> Bool)?
    var mainSourceEpoch: (@MainActor (String) -> String?)?
    private var mainConversationID: String?

    init(service: MacAgentRoomService) { self.service = service }

    private func runService<T: Sendable>(_ body: @escaping @Sendable (MacAgentRoomService) throws -> T) async throws -> T {
        let service = service
        return try await Task.detached { try body(service) }.value
    }

    /// Load the experts who belong to this conversation. A later call replaces an unfinished one.
    func restoreConversation(_ conversationID: String) async {
        restoreEpoch &+= 1
        let epoch = restoreEpoch
        if conversationAssociation?.conversationID != conversationID { conversationAssociation = nil; directoryError = nil }
        do {
            mainConversationID = conversationID
            let remote = mainIsRemote?() == true
            let restored = remote ? try await mainAssociation(for: conversationID) : try await runService { try $0.forConversation(conversationID) }
            guard (mainIsRemote?() == true) == remote else { return }
            if epoch == restoreEpoch, !Task.isCancelled { conversationAssociation = restored }
        } catch { if epoch == restoreEpoch, !Task.isCancelled { directoryError = error.localizedDescription } }
    }

    private func mainRead<T: Decodable>(_ command: [String: MacCanonicalJSONValue], owner: String?) async throws -> T {
        guard let mainCommand else { throw MacApplicationPortError.serviceUnavailable }
        let value = try await mainCommand(owner, .object(command))
        return try AppleJSONCodec.decoder.decode(T.self, from: AppleJSONCodec.encoder.encode(value))
    }
    private func mainAssociation(for conversationID: String) async throws -> MacConversationRoomAssociation? {
        let association: MacConversationRoomAssociation? = try await mainRead(
            ["type": .string("for_conversation"), "conversation_id": .string(conversationID)], owner: conversationID)
        if let association { try MacAgentRoomService.validate(association, conversationID: conversationID) }
        return association
    }
    /// The member a history belongs to, while that member is still in the conversation.
    func currentMember(_ child: AppleExpertChildConversation, parentID: String) async throws -> MacRoomParticipant {
        guard child.isCurrent, child.active,
              let member = try await runService({ try $0.forConversation(parentID) })?.room.room.participants.first(where: {
                  $0.active && $0.id == child.participantID && $0.agentID == child.agentID
                      && $0.agentRevision == child.agentRevision && $0.contextConversationID == child.conversationID
              }) else { throw MacApplicationPortError.rejected(String(localized: "This expert history is read only")) }
        return member
    }
    /// Check that the expert is still as shown, bring an older member up to date, and return the member if there is one.
    func prepareExpertMention(_ shown: MacPersistentAgent, conversationID: String, isPersisted: Bool) async throws -> MacRoomParticipant? {
        guard !requiresMainSource || mainSourceReady else { throw MacApplicationPortError.serviceUnavailable }
        let isRemote = mainCommand != nil
        let agents: MacAgentDirectory = isRemote ? try await mainRead(["type": .string("directory")], owner: conversationID)
            : try await runService { try $0.directory() }
        guard let agent = agents.agents.first(where: { $0.id == shown.id && $0.availability == "active" }), agent.revision == shown.revision else {
            throw MacApplicationPortError.rejected(isRemote
                ? String(localized: "The selected expert changed. Select it again.", table: "Chat")
                : String(localized: "The mentioned assistant is unavailable. Remove or replace the mention.", table: "Chat"))
        }
        guard isPersisted else { return nil }
        func load() async throws -> MacConversationRoomAssociation? {
            isRemote ? try await mainAssociation(for: conversationID) : try await runService { try $0.forConversation(conversationID) }
        }
        var association = try await load()
        if let room = association?.room,
           let member = room.room.participants.first(where: { $0.agentID == agent.id && $0.active }), member.agentRevision != agent.revision {
            if isRemote {
                let _: MacAgentRoomSnapshot = try await mainRead(["type": .string("rejoin"), "input": .object([
                    "room_id": .string(room.room.id), "expected_room_revision": .signedInteger(room.revision),
                    "agent_id": .string(agent.id), "expected_agent_revision": .signedInteger(agent.revision),
                    "at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000)),
                ])], owner: conversationID)
            } else { _ = try await runService { try $0.rejoin(agent: agent, room: room) } }
            association = try await load()
        }
        if mainConversationID == conversationID { conversationAssociation = association }
        return association?.room.room.participants.first { $0.active && $0.agentID == agent.id }
    }
    func refreshExpertDirectory() async {
        guard !requiresMainSource || mainSourceReady else { return }
        let owner = mainConversationID
        do {
            let fresh: MacAgentDirectory = mainCommand != nil
                ? try await mainRead(["type": .string("directory")], owner: owner)
                : try await runService { try $0.directory() }
            guard owner == mainConversationID else { return }
            directory = fresh.agents; directoryError = nil
        } catch { if owner == mainConversationID { directoryError = error.localizedDescription } }
    }
    @discardableResult
    func createAgent(name: String, description: String, color: AppleIdentityColor, defaults: MacCanonicalJSONValue) async -> String? {
        let id = UUID().uuidString.lowercased()
        do {
            let updated = try await runService { try $0.createAgent(id: id, name: name, description: description, color: color, defaults: defaults, directory: $0.directory()) }
            directory = updated.agents; directoryError = nil; return id
        } catch { directoryError = error.localizedDescription; return nil }
    }
    func updateAgent(_ agent: MacPersistentAgent, name: String, description: String, color: AppleIdentityColor? = nil, isEnabled: Bool, defaults: MacCanonicalJSONValue? = nil) async {
        do {
            let updated = try await runService {
                try $0.updateAgent(agent, name: name, description: description, color: color, availability: isEnabled ? "active" : "archived", directory: $0.directory(), defaults: defaults)
            }
            directory = updated.agents; directoryError = nil
        } catch { directoryError = error.localizedDescription }
    }
}

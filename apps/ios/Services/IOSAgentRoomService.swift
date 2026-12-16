// SPDX-License-Identifier: Apache-2.0
// Typed mobile adapter for canonical shared rooms. No client-owned member database.
import Foundation

nonisolated enum IOSExpertMentionFailure: LocalizedError {
    case requiresRejoin
    var errorDescription: String? { String(localized: "experts.mention.rejoin_message") }
}

typealias IOSRoomParticipant = AppleRoomParticipant
typealias IOSAgentRoom = AppleAgentRoom
typealias IOSAgentRoomSnapshot = AppleAgentRoomSnapshot
typealias IOSConversationRoomAssociation = AppleConversationRoomAssociation
typealias IOSPersistentAgent = ApplePersistentAgent<AgentCoreJSONValue>
typealias IOSAgentDirectory = AppleAgentDirectory<AgentCoreJSONValue>
typealias IOSRoomSubmissionInput = AppleRoomSubmissionInput
typealias IOSRoomSubmission = AppleRoomSubmission<AgentCoreJSONValue>

extension AppleRoomParticipant {
    nonisolated func executionRevision() throws -> Int64 {
        guard let agentRevision, agentRevision >= 0 else { throw IOSExpertMentionFailure.requiresRejoin }
        return agentRevision
    }
}

typealias IOSAgentRoomService = AppleAgentRoomService

nonisolated extension AppleAgentRoomService {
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
        _ = try rejoin(agent: agent, room: association.room)
        return try ensureForConversation(conversationID)
    }

    func validateMention(agentID: String, expectedAgentRevision: Int64) throws -> IOSPersistentAgent {
        guard let agent = try directory().agents.first(where: { $0.id == agentID && $0.availability == "active" }),
              agent.revision == expectedAgentRevision else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "experts.mention.changed"))
        }
        return agent
    }
}

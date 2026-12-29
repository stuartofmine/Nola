// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

nonisolated struct AppleRoomParticipant: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let agentID: String
    // iOS can present a participant awaiting rejoin. macOS requires a revision on read.
    #if os(iOS)
    let agentRevision: Int64?
    #else
    let agentRevision: Int64
    #endif
    let displayName: String
    let description: String
    let contextConversationID: String
    let active: Bool
    /// The colour of the expert. Older hosts do not send one.
    var color: String? = nil

    enum CodingKeys: String, CodingKey {
        case id, active, description, color
        case agentID = "agent_id"
        case agentRevision = "agent_revision"
        case displayName = "display_name"
        case contextConversationID = "context_conversation_id"
    }
}

nonisolated extension AppleRoomParticipant {
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        agentID = try c.decode(String.self, forKey: .agentID)
        #if os(iOS)
        agentRevision = try c.decodeIfPresent(Int64.self, forKey: .agentRevision)
        #else
        agentRevision = (try? c.decodeIfPresent(Int64.self, forKey: .agentRevision)) ?? 0
        #endif
        displayName = try c.decode(String.self, forKey: .displayName)
        description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        contextConversationID = try c.decode(String.self, forKey: .contextConversationID)
        active = try c.decode(Bool.self, forKey: .active)
    }
}

nonisolated struct AppleAgentRoom: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let title: String
    let participants: [AppleRoomParticipant]
}

nonisolated struct AppleAgentRoomSnapshot: Codable, Equatable, Sendable {
    let revision: Int64
    let room: AppleAgentRoom
}

/// Durable association with an ordinary conversation; reading never creates or executes.
nonisolated struct AppleConversationRoomAssociation: Codable, Equatable, Sendable {
    let conversationID: String
    let roomID: String
    let revision: Int64
    let room: AppleAgentRoomSnapshot
    enum CodingKeys: String, CodingKey {
        case conversationID = "conversation_id", roomID = "room_id", revision, room
    }
}

nonisolated struct ApplePersistentAgent<JSON: Codable & Sendable>: Codable, Identifiable, Sendable {
    let id: String
    let name: String
    let description: String
    let revision: Int64
    let availability: String
    let defaults: JSON
    /// Core's translations of a built-in expert's untouched texts, by field and language.
    var localized: [String: [String: String]]? = nil
    /// Core always names one. Older hosts do not.
    var color: String? = nil

    var identityColor: AppleIdentityColor { .init(core: color) }

    /// For display. Mentions and edits use `name`, the saved handle.
    var displayName: String { shown("name", name) }
    var displayDescription: String { shown("description", description) }

    func matches(_ query: String) -> Bool {
        [name, description, displayName, displayDescription].contains { $0.localizedStandardContains(query) }
    }

    private func shown(_ field: String, _ saved: String) -> String {
        guard let copy = localized?[field] else { return saved }
        let text = AppleExpertRoleTemplate.localized(copy, locale: .current)
        return text.isEmpty ? saved : text
    }
}

nonisolated struct AppleAgentDirectory<JSON: Codable & Sendable>: Codable, Sendable {
    let revision: Int64?
    let agents: [ApplePersistentAgent<JSON>]
}

nonisolated struct AppleRoomSubmissionInput: Codable, Equatable, Sendable {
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

nonisolated struct AppleRoomSubmission<JSON: Codable & Sendable>: Codable, Identifiable, Sendable {
    let revision: Int64
    let input: AppleRoomSubmissionInput
    let state: String
    let selectedParticipantID: String?
    let failureCode: String?
    let executionID: String?
    let terminal: JSON?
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

nonisolated struct AppleRoomExecutionIntent: Codable, Equatable, Sendable {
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
            let identity: AppleRemoteSubmissionIdentity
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

nonisolated struct AppleRoomExecutionClaim<JSON: Codable & Sendable>: Decodable, Sendable {
    let submission: AppleRoomSubmission<JSON>
    let dispatchPermitted: Bool
    enum CodingKeys: String, CodingKey {
        case submission
        case dispatchPermitted = "dispatch_permitted"
    }
}

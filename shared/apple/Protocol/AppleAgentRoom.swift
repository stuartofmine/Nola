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
        color = try c.decodeIfPresent(String.self, forKey: .color)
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

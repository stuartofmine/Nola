// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Defines canonical conversation knowledge and recall projections.

import Foundation

nonisolated struct MacConversationKnowledge: Codable, Sendable, Equatable {
    var keyPointsMarkdown: String
    var wikiMarkdown: String
    var updatedAt: Date?

    static let empty = MacConversationKnowledge(
        keyPointsMarkdown: "",
        wikiMarkdown: "",
        updatedAt: nil
    )

    var isEmpty: Bool {
        keyPointsMarkdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && wikiMarkdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}
nonisolated struct MacContextArchiveRecord: Codable, Sendable, Equatable {
    let conversationID: String
    let archiveID: String
    let archiveDigest: String
    let payloadDigest: String
    let summary: String
    let messageIDs: [String]
    let createdAt: Date
}

nonisolated struct MacConversationRecallResult: Identifiable, Sendable, Equatable {
    enum Source: String, Sendable {
        case originalMessage
        case compactionSummary
    }

    let id: String
    let source: Source
    let role: MacChatMessage.Role?
    let content: String
    let snippet: String
    let messageID: String
    let partID: String
    let messageOrdinal: Int64
    let startCharacter: Int64
}

nonisolated struct MacCanonicalConversationTextMatch: Decodable, Sendable {
    let messageID: String
    let partID: String
    let role: String
    let messageOrdinal: Int64
    let snippet: String
    let startCharacter: Int64

    private enum CodingKeys: String, CodingKey {
        case role, snippet
        case messageID = "message_id"
        case partID = "part_id"
        case messageOrdinal = "message_ordinal"
        case startCharacter = "start_character"
    }
}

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

    static var texts: [WritableKeyPath<MacConversationKnowledge, String>] { [\.keyPointsMarkdown, \.wikiMarkdown] }
    var fields: [String: Any] { ["keyPointsMarkdown": keyPointsMarkdown, "wikiMarkdown": wikiMarkdown] }
}

/// Notes as typed here, and the text in Core that the edit began from.
nonisolated struct MacKnowledgeEdit: Sendable { let knowledge, base: MacConversationKnowledge }

/// What Core holds after a save. `refused`: an edited text had also changed
/// elsewhere, and the edit was not saved.
nonisolated struct MacConversationSaveReceipt: Sendable {
    /// Nil when the settings were not written.
    let previousRevision: Int64?
    let revision: Int64
    var knowledge: MacConversationKnowledge? = nil
    var refused = false
    /// Settings that were refused do not hold back the notes.
    var settingsError: (any Error)? = nil
}

nonisolated extension Result where Success == MacConversationSaveReceipt, Failure == any Error {
    var settingsError: (any Error)? {
        switch self { case .success(let receipt): receipt.settingsError; case .failure(let error): error }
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

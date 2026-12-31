// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// One page of an expert's own conversation, from one Core read.
nonisolated struct AppleExpertChildHistory<Window: Decodable & Sendable>: Decodable, Sendable {
    let version: Int
    let conversationID: String
    let childConversationID: String
    let roomID: String
    let roomRevision: Int64
    let sourceOwner: AppleConversationSourceOwner
    let window: Window
    enum CodingKeys: String, CodingKey {
        case version, window
        case conversationID = "conversation_id", childConversationID = "child_conversation_id"
        case roomID = "room_id", roomRevision = "room_revision", sourceOwner = "source_owner"
    }
    func validate(parentID: String, childID: String) throws {
        guard version == 1, conversationID == parentID, childConversationID == childID,
              !roomID.isEmpty, roomRevision >= 0, sourceOwner != .unavailable else {
            throw CocoaError(.coderReadCorrupt)
        }
    }
}

extension AppleExpertChildHistory: Equatable where Window: Equatable {}

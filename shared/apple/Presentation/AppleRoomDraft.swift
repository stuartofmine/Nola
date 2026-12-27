// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

nonisolated struct AppleRoomDraft: Codable, Equatable, Sendable {
    var text = ""
    var participantID: String?
    var revision: UInt64 = 0

    var mentionQuery: String? { ExpertMentionQuery.atEnd(of: text)?.query }

    mutating func mention(_ id: String) {
        if mentionQuery != nil, let at = text.lastIndex(of: "@") { text = String(text[..<at]) }
        participantID = id
        revision &+= 1
    }

    mutating func acknowledge(revision submitted: UInt64) {
        guard revision == submitted else { return }
        text = ""
        participantID = nil
        revision &+= 1
    }
}

nonisolated struct ApplePendingRoomSubmission: Codable, Equatable, Identifiable, Sendable {
    let input: AppleRoomSubmissionInput
    let draftRevision: UInt64
    var failure: String?
    var sending = true
    var id: String { input.submissionID }
}

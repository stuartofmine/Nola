// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

nonisolated struct AppleBotWorkspaceDocs: Decodable, Equatable, Sendable {
    var soul_md = ""
    var agents_md = ""
    var memory_md = ""

    enum Document: String, CaseIterable, Identifiable, Sendable {
        case soul = "soul.md"
        case agents = "agents.md"
        case memory = "memory.md"
        var id: String { rawValue }
    }

    subscript(_ document: Document) -> String {
        get {
            switch document {
            case .soul: soul_md
            case .agents: agents_md
            case .memory: memory_md
            }
        }
        set {
            switch document {
            case .soul: soul_md = newValue
            case .agents: agents_md = newValue
            case .memory: memory_md = newValue
            }
        }
    }

    // Rust checks the original bytes, including canonically equivalent Unicode edits.
    func changed(_ document: Document, since other: Self) -> Bool {
        !self[document].utf8.elementsEqual(other[document].utf8)
    }

    static func == (lhs: Self, rhs: Self) -> Bool {
        !Document.allCases.contains { lhs.changed($0, since: rhs) }
    }

    /// Preserve both text and its base version for dirty documents. A settings
    /// receipt is not an acknowledgement of unrelated document edits.
    mutating func refresh(_ latest: Self, drafts: inout Self) {
        for doc in Document.allCases where !drafts.changed(doc, since: self) {
            self[doc] = latest[doc]
            drafts[doc] = latest[doc]
        }
    }
}

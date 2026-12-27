// SPDX-License-Identifier: AGPL-3.0-only
// Shared iOS/macOS authority rule for complete text snapshots. The renderer
// decides how to parse and reveal a delta; this rule never paces or queues it.
// A shorter or divergent snapshot is a replacement, including empty content.

import Foundation

nonisolated enum AuthoritativeTextReconciliation: Equatable, Sendable {
    case unchanged
    case append(String)
    case replace(String)

    /// Core journals and projections use exact UTF-8 offsets. Unicode-equivalent
    /// strings may have different bytes, and appending a scalar can change the
    /// preceding grapheme (emoji, combining accents, or a split CRLF).
    static func reconcile(authoritative: String, accepted: String) -> Self {
        if accepted.isEmpty { return authoritative.isEmpty ? .unchanged : .append(authoritative) }
        let old = accepted.utf8
        let next = authoritative.utf8
        let count = old.count
        guard next.count >= count else { return .replace(authoritative) }

        let matches = old.withContiguousStorageIfAvailable { prefix in
            next.withContiguousStorageIfAvailable { bytes in
                guard let p = prefix.baseAddress, let b = bytes.baseAddress else { return false }
                return p == b || memcmp(p, b, count) == 0
            } ?? next.starts(with: prefix)
        } ?? next.starts(with: old)
        guard matches else { return .replace(authoritative) }
        if next.count == count { return .unchanged }

        let end = next.index(next.startIndex, offsetBy: count)
        guard let boundary = String.Index(end, within: authoritative) else { return .replace(authoritative) }
        return .append(String(authoritative[boundary...]))
    }
}


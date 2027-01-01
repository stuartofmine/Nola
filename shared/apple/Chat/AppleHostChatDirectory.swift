// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

nonisolated extension AppleHostConversation {
    var displayTitle: String? {
        guard let value = title?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        return value
    }

    var project: String? {
        // Hosts normally supply a leaf name. Do not expose an older Host's
        // absolute workspace path in either the picker or its search index.
        workspace_display_name?.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init)
    }

    var changedAt: Date? {
        guard let stamp = updated_at_ms ?? created_at_ms, stamp > 0 else { return nil }
        return Date(timeIntervalSince1970: Double(stamp) / 1_000)
    }

    var summary: String {
        [botName, project].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }
}

/// Only presentation state lives here. Each page belongs to the same paired
/// endpoint and store epoch. A refresh replaces all previously visible pages
/// together, without dropping the search query or a scroll anchor.
struct AppleHostChatDirectory {
    nonisolated static let pageSize = 500
    private(set) var rows: [AppleHostConversation] = []
    private(set) var repeatedTitles = Set<String>()
    private(set) var storeEpoch: String?
    private(set) var nextOffset: Int?
    private(set) var reportedName: String?
    private var loadedPages = 0

    func matching(_ query: String) -> [AppleHostConversation] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return rows }
        return rows.filter { row in
            [row.id, row.title, row.project, row.botName].contains {
                $0?.localizedStandardContains(needle) == true
            }
        }
    }

    @MainActor
    func loading(_ host: AppleContinuityHost, earlier: Bool = false, automatic: Bool = false) async throws -> Self {
        // Share the offline cooldown with the rest of the paired client. An
        // explicit retry can probe the host even while automatic reads pause.
        try await AppleHostReadGate.read(from: host.endpoint.baseURL, retry: !automatic || earlier) {
            try await loadPages(host, earlier: earlier)
        }
    }

    @MainActor
    private func loadPages(_ host: AppleContinuityHost, earlier: Bool) async throws -> Self {
        var result = earlier ? self : Self()
        var seen = Set(result.rows.map(\.id))
        var cursor: Int? = earlier ? nextOffset : 0
        var epoch = storeEpoch
        for _ in 0..<(earlier ? 1 : max(1, loadedPages)) {
            guard let offset = cursor else { break }
            try Task.checkCancellation()
            guard host.stillSelected else { throw AppleContinuityError.unpaired }
            let page = try await host.conversationPage(offset: offset, expectedStoreEpoch: epoch)
            try Task.checkCancellation()
            guard host.stillSelected, (loadedPages == 0 && result.loadedPages == 0) || page.storeEpoch == epoch else {
                throw AppleContinuityError.unpaired
            }
            if offset == 0 { result.reportedName = page.hostName }
            epoch = page.storeEpoch
            result.rows.append(contentsOf: page.rows.filter { seen.insert($0.id).inserted })
            result.loadedPages += 1
            cursor = page.next
        }
        var titles = Set<String>()
        for row in result.rows {
            if let title = row.displayTitle, !titles.insert(title).inserted {
                result.repeatedTitles.insert(title)
            }
        }
        result.storeEpoch = epoch
        result.nextOffset = cursor
        return result
    }
}

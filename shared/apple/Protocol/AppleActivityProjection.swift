// SPDX-License-Identifier: AGPL-3.0-only
// Core history metadata shared by both Apple clients; no execution authority.
import Foundation

// Core reserves these IDs for scheduled occurrences and Web-triggered runs.
// Opening an existing run must not add it to the editable chat directory.
nonisolated enum AppleActivityConversation {
    static func isAutomation(_ id: String) -> Bool {
        id.hasPrefix("automation:") || id.hasPrefix("auto-") || id.hasPrefix("auto_")
    }
}

nonisolated struct AppleActivityCursor: Codable, Sendable {
    let created_at_ms: Int64
    let run_id: String
}
nonisolated struct AppleActivityQuery: Encodable, Sendable {
    let source: String?
    let section: String?
    let needs_response: Bool
    let query: String
    let cursor: AppleActivityCursor?
    let limit: Int
    let locale: String?

    init(
        source: String?,
        needs_response: Bool,
        query: String,
        cursor: AppleActivityCursor?,
        limit: Int,
        section: String? = nil,
        locale: String? = Locale.preferredLanguages.first
    ) {
        self.source = source
        self.section = section
        self.needs_response = needs_response
        self.query = query
        self.cursor = cursor
        self.limit = limit
        self.locale = locale
    }
}
nonisolated struct AppleActivityAction: Decodable, Identifiable, Hashable, Sendable {
    let id: String
    let style: String?
    let target_id: String?
}
nonisolated struct AppleActivityPage: Decodable, Sendable {
    let entries: [AppleActivityEntry]
    let next_cursor: AppleActivityCursor?
}
nonisolated struct AppleActivityEntry: Decodable, Identifiable, Hashable, Sendable {
    var id: String { run_id }
    let run_id: String
    let conversation_id: String
    let assistant_message_id: String
    let source: String
    let title: String
    let summary: String?
    let section: String
    let action_kind: String?
    let interaction_request_id: String?
    let progress_text: String?
    let created_at_ms: Int64
    let completed_at_ms: Int64?
    let status: String
    let needs_response: Bool
    let is_current: Bool
    let work_id: String?
    let branch: String?
    let backend: String?
    let execution_backend: String?
    let resolved_model: String?
    let reasoning_effort: String?
    let notification_id: String?
    let count: Int?
    let tier: String?
    let actions: [AppleActivityAction]?
    var date: Date { Date(timeIntervalSince1970: Double(created_at_ms) / 1000) }

    var routingPillText: String? {
        appleTaskRoutingPillText(
            executionBackend: execution_backend ?? backend,
            resolvedModel: resolved_model
        )
    }

    var displaySummary: String {
        let candidate = (summary ?? progress_text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return candidate
    }
}
nonisolated struct AppleActivityDetail: Decodable, Sendable {
    let entry: AppleActivityEntry
    let result_text: String?
    let result_has_more: Bool
    let explanation: String?
    let source_conversation_id: String?
    let review_in_source: Bool
    let execution_host_id: String?
    let context_scope: String
}

// SPDX-License-Identifier: Apache-2.0
// Core history metadata shared by both Apple clients; no execution authority.
import Foundation
nonisolated struct AppleActivityCursor: Codable, Sendable {
    let created_at_ms: Int64
    let run_id: String
}
nonisolated struct AppleActivityQuery: Encodable, Sendable {
    let source: String?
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
        locale: String? = Locale.preferredLanguages.first
    ) {
        self.source = source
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
    let section: String?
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
    let notification_id: String?
    let count: Int?
    let tier: String?
    let actions: [AppleActivityAction]?
    var date: Date { Date(timeIntervalSince1970: Double(created_at_ms) / 1000) }

    var resolvedSection: String {
        if let section, !section.isEmpty { return section }
        if needs_response || status == "failed" || status == "error" || status == "waiting" || status == "waiting_input" || status == "waiting_for_input" {
            return "attention"
        }
        if status == "running" || status == "in_progress" {
            return "running"
        }
        return "outcome"
    }

    var resolvedActionKind: String {
        if let action_kind, !action_kind.isEmpty { return action_kind }
        switch resolvedSection {
        case "attention":
            return (status == "failed" || status == "error") ? "retry" : "reply"
        case "running":
            return "inspect"
        default:
            return "open"
        }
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

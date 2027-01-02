// SPDX-License-Identifier: AGPL-3.0-only
// Core history metadata shared by both Apple clients; no execution authority.
import Foundation
import SwiftUI

// Core reserves these IDs for scheduled occurrences and Web-triggered runs.
// Opening an existing run must not add it to the editable chat directory.
nonisolated enum AppleActivityConversation {
    static func isAutomation(_ id: String) -> Bool {
        id.hasPrefix("automation:") || id.hasPrefix("auto-") || id.hasPrefix("auto_")
    }
}

nonisolated struct AppleActivityCursor: Codable, Hashable, Sendable {
    let created_at_ms: Int64
    let run_id: String
}
nonisolated struct AppleActivityQuery: Encodable, Hashable, Sendable {
    let source: String?
    let section: String?
    let needs_response: Bool
    let query: String
    var cursor: AppleActivityCursor?
    let limit: Int
    let locale: String?
    /// The history of one task.
    let automation_id: String?

    init(
        source: String?,
        needs_response: Bool,
        query: String,
        cursor: AppleActivityCursor?,
        limit: Int,
        section: String? = nil,
        locale: String? = Locale.preferredLanguages.first,
        automation_id: String? = nil
    ) {
        self.source = source
        self.section = section
        self.needs_response = needs_response
        self.query = query
        self.cursor = cursor
        self.limit = limit
        self.locale = locale
        self.automation_id = automation_id
    }
}
/// Something the user can do with an entry or a delegated task. Core writes the
/// words and decides what has to be confirmed.
nonisolated struct AppleCoreAction: Decodable, Identifiable, Hashable, Sendable {
    struct Confirmation: Decodable, Hashable, Sendable {
        let title, text: String
    }

    let id, label: String
    let style: String?
    /// Sent to Core as it is.
    let command: [String: String]?
    /// Asked first, when work would be lost.
    let confirm: Confirmation?
    /// The conversation that "open" leads to.
    var conversation_id: String? = nil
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
    let status_text: String?
    let needs_response: Bool
    let opens: String?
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
    let actions: [AppleCoreAction]?
    var date: Date { Date(timeIntervalSince1970: Double(created_at_ms) / 1000) }
    var wentWrong: Bool { Self.wentWrong(status) }
    static func wentWrong(_ status: String) -> Bool { ["failed", "blocked", "incomplete"].contains(status) }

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

extension View {
    /// Asks before an action that loses work, in the words of Core.
    @MainActor
    func confirmsCoreAction(_ action: Binding<AppleCoreAction?>, perform: @escaping @MainActor (AppleCoreAction) -> Void) -> some View {
        confirmationDialog(
            action.wrappedValue?.confirm?.title ?? "",
            isPresented: Binding(get: { action.wrappedValue != nil }, set: { if !$0 { action.wrappedValue = nil } }),
            titleVisibility: .visible,
            presenting: action.wrappedValue
        ) { action in
            Button(action.label, role: .destructive) { perform(action) }
        } message: { action in
            Text(action.confirm?.text ?? "")
        }
    }
}

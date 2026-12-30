// SPDX-License-Identifier: AGPL-3.0-only
// Editing a sent question. Core cuts the replaced turns when the edited turn is admitted.
import Foundation

nonisolated struct ApplePrepareInPlaceResend: Codable, Equatable, Sendable {
    let operation_id: String
    let conversation_id: String
    let message_id: String
    let expected_revision: Int64
    let expected_message_revision: UInt64
    let edited_text: String
    let created_at_ms: Int64
    var selected_experts: [AppleMainExpertSelectionEntry]? = nil
    var expert_mentions: AppleExpertMentions? = nil
    var expected_source_store_epoch: String? = nil
}
/// The turns a paired computer has to replace. A computer that already went on refuses them.
nonisolated struct AppleResendReplacement: Codable, Equatable, Sendable {
    let from_run_id: String
    let latest_run_id: String
}
nonisolated struct ApplePreparedInPlaceResend: Codable, Equatable, Sendable {
    let input: ApplePrepareInPlaceResend
    let run_id: String
    let user_message_id: String
    /// Only for a chat on a paired computer that took part in the replaced turns.
    var replacement: AppleResendReplacement? = nil
}

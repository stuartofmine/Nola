// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// Immutable admission owner shared by Apple Host clients.
nonisolated struct AppleRemoteSubmissionIdentity: Codable, Equatable, Sendable {
    let source_host_id: String
    let client_id: String
    let conversation_id: String
    let submission_id: String
    let user_message_id: String
    let assistant_message_id: String
}

/// Transport acknowledgement is not a terminal Run receipt.
nonisolated struct AppleRemoteCancellationRequest: Encodable, Sendable {
    let identity: AppleRemoteSubmissionIdentity

    init(identity: AppleRemoteSubmissionIdentity) {
        self.identity = identity
    }

    func object() throws -> [String: Any] {
        guard let object = try JSONSerialization.jsonObject(with: JSONEncoder().encode(self)) as? [String: Any] else {
            throw EncodingError.invalidValue(self, .init(codingPath: [], debugDescription: "Invalid cancellation envelope"))
        }
        return object
    }
}

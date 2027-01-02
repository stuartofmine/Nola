// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// An assignment describes the requested execution target. Only a lease
/// supplies the actual worker, and neither field grants child-session access.
nonisolated public struct AppleTaskAssignment: Codable, Hashable, Sendable {
    public let kind: String
    public let name, botID, targetNodeID: String?

    enum CodingKeys: String, CodingKey {
        case kind, name, botID = "bot_id", targetNodeID = "target_node_id"
    }

    var displayName: String? {
        guard let name = name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else { return nil }
        return name
    }
}

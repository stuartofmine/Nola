// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// Host-resolved identities only. This layer never chooses among model candidates.
nonisolated enum AppleRemoteHostModelCatalog {
    enum Failure: LocalizedError {
        case invalidCatalog
        var errorDescription: String? {
            switch self {
            case .invalidCatalog: "Invalid model catalog from the paired Host."
            }
        }
    }
    struct Profile: Equatable, Sendable {
        let hostID: String
        let profileID: String
        let revision: UInt64
        let displayName: String
        let modelName: String
        /// Core's answer: it only makes pictures or videos, so nobody can chat with it.
        var onlyMedia = false
    }
    static func profiles(settings: [String: Any], expectedHostID: String?) throws -> [Profile] {
        struct Record: Decodable {
            let profile_id: String
            let revision: UInt64
            let display_name: String
            let model_name: String
            let only_media: Bool?
        }
        guard let hostID = (settings["host_identity"] as? [String: Any])?["id"] as? String,
              !hostID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              expectedHostID == nil || expectedHostID == hostID,
              let records = settings["model_profiles"] as? [[String: Any]] else { throw Failure.invalidCatalog }
        let decoded = try JSONDecoder().decode([Record].self, from: JSONSerialization.data(withJSONObject: records))
        guard Set(decoded.map(\.profile_id)).count == decoded.count,
              decoded.allSatisfy({ !$0.profile_id.isEmpty && $0.revision > 0 && !$0.model_name.isEmpty }) else {
            throw Failure.invalidCatalog
        }
        return decoded.map { Profile(hostID: hostID, profileID: $0.profile_id, revision: $0.revision,
                                     displayName: $0.display_name, modelName: $0.model_name, onlyMedia: $0.only_media == true) }
    }
}

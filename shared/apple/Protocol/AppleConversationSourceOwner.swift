// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// Durable source provenance, independent of whether a Run is still active.
nonisolated public enum AppleConversationSourceOwner: Decodable, Equatable, Sendable {
    case local
    case remote(hostID: String, storeEpoch: String)
    case unavailable

    private enum CodingKeys: String, CodingKey { case kind, source_host_id, source_store_epoch }
    private struct Field: CodingKey {
        let stringValue: String
        let intValue: Int? = nil
        init?(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { return nil }
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Field.self)
        let values = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try values.decode(String.self, forKey: .kind)
        let expected: Set<String> = kind == "remote" ? ["kind", "source_host_id", "source_store_epoch"] : ["kind"]
        guard Set(fields.allKeys.map(\.stringValue)) == expected else {
            throw DecodingError.dataCorruptedError(forKey: .kind, in: values, debugDescription: "Unexpected source ownership fields")
        }
        switch kind {
        case "local": self = .local
        case "unavailable": self = .unavailable
        case "remote":
            let host = try values.decode(String.self, forKey: .source_host_id)
            let epoch = try values.decode(String.self, forKey: .source_store_epoch)
            guard !host.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  !epoch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw DecodingError.dataCorruptedError(forKey: .kind, in: values, debugDescription: "Incomplete source ownership")
            }
            self = .remote(hostID: host, storeEpoch: epoch)
        default:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: values, debugDescription: "Unsupported source ownership")
        }
    }
}

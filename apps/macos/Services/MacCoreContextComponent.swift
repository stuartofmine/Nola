// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: The blocks of context that a run of the Mac gives to Core besides the message.

import Foundation

typealias MacCoreJSONValue = AppleCoreScalarJSON

nonisolated struct MacCoreContextComponentSource: Codable, Equatable, Sendable {
    let platform: String?
    let uri: String?
    let title: String?
    let mimeType: String?
    let observedAt: String?
    let authorization: String?
    let maximumAgeMinutes: UInt64?

    init(
        platform: String? = "macos",
        uri: String? = nil,
        title: String? = nil,
        mimeType: String? = nil,
        observedAt: String? = nil,
        authorization: String? = nil,
        maximumAgeMinutes: UInt64? = nil
    ) {
        self.platform = platform
        self.uri = uri
        self.title = title
        self.mimeType = mimeType
        self.observedAt = observedAt
        self.authorization = authorization
        self.maximumAgeMinutes = maximumAgeMinutes
    }

    enum CodingKeys: String, CodingKey {
        case platform, uri, title
        case mimeType = "mime_type"
        case observedAt = "observed_at"
        case authorization
        case maximumAgeMinutes = "maximum_age_minutes"
    }
}

nonisolated struct MacCoreContextComponent: Codable, Equatable, Sendable {
    let kind: String
    let id: String
    let content: MacCoreJSONValue
    let source: MacCoreContextComponentSource?
    let contextSourceID: String?

    enum CodingKeys: String, CodingKey {
        case kind, id, content, source, contextSourceID = "context_source_id"
    }

    init(kind: String, id: String, content: String, source: MacCoreContextComponentSource? = .init(), contextSourceID: String? = nil) {
        self.kind = kind
        self.id = id
        self.content = .string(content)
        self.contextSourceID = contextSourceID
        self.source = source
    }
    init(kind: String, id: String, content: MacCoreJSONValue, source: MacCoreContextComponentSource? = nil) {
        self.kind = kind; self.id = id; self.content = content; self.source = source
        self.contextSourceID = nil
    }

}

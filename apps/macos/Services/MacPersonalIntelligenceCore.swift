// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Bridges the shared Rust personal-intelligence recall engine into the macOS client.

import Foundation

typealias MacCoreJSONValue = AppleCoreScalarJSON

nonisolated struct MacCoreContextMessage: Codable, Equatable, Sendable {
    let id: String
    let role: String
    let content: String
}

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

enum MacContextCore {
    private nonisolated struct Request: Encodable {
        let messages: [MacCoreContextMessage]
        let components: [MacCoreContextComponent]
        let budget: [String: Int]
    }

    // The inspector only needs metrics. Avoid decoding another full transcript.
    private nonisolated struct Response: Decodable {
        let metrics: AppleContextMetrics
    }

    static func metrics(
        messages: [MacCoreContextMessage],
        components: [MacCoreContextComponent],
        contextWindowTokens: Int
    ) -> AppleContextMetrics? {
        let request = Request(messages: messages, components: components,
                              budget: ["context_window_tokens": contextWindowTokens])
        return AppleContextPreparation.prepare(request, as: Response.self)?.metrics
    }
}

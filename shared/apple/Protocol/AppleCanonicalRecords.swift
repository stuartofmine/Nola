// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

#if os(macOS)
typealias NativeSemanticMemory = MacCanonicalSemanticMemoryRecord
#else
typealias NativeSemanticMemory = IOSCanonicalSemanticMemoryRecord
#endif

nonisolated struct AppleCanonicalProductSetting: Codable, Equatable, Sendable {
    let key: String
    let valueJSON: String
    let revision: Int64
    let updatedAtMs: Int64

    private enum CodingKeys: String, CodingKey {
        case key, revision
        case valueJSON = "value_json"
        case updatedAtMs = "updated_at_ms"
    }
}

nonisolated struct AppleCanonicalPendingSyncChange: Codable, Equatable, Sendable {
    let operationID: String
    let entityType: String
    let entityID: String
    let revision: Int64
    let deleted: Bool
    let payloadJSON: String
    let createdAtMs: Int64

    private enum CodingKeys: String, CodingKey {
        case revision, deleted
        case operationID = "operation_id"
        case entityType = "entity_type"
        case entityID = "entity_id"
        case payloadJSON = "payload_json"
        case createdAtMs = "created_at_ms"
    }
}

nonisolated struct AppleCanonicalSyncCursor: Codable, Equatable, Sendable {
    let replicaID: String
    let cursor: Int64
    let updatedAtMs: Int64

    private enum CodingKeys: String, CodingKey {
        case cursor
        case replicaID = "replica_id"
        case updatedAtMs = "updated_at_ms"
    }
}

nonisolated struct AppleCanonicalRemoteSyncChange: Codable, Equatable, Sendable {
    let cursor: Int64
    let operationID: String
    let entityType: String
    let entityID: String
    let revision: Int64
    let deleted: Bool
    let payloadJSON: String
    let createdAtMs: Int64

    private enum CodingKeys: String, CodingKey {
        case cursor, revision, deleted
        case operationID = "operation_id"
        case entityType = "entity_type"
        case entityID = "entity_id"
        case payloadJSON = "payload_json"
        case createdAtMs = "created_at_ms"
    }
}

nonisolated struct AppleCanonicalRemoteSyncPageResult: Codable, Equatable, Sendable {
    let applied: Int
    let skipped: Int
    let cursor: Int64
}

/// What the last contact with an MCP server showed. Core finds and keeps it.
nonisolated struct AppleMCPServerState: Decodable, Hashable, Sendable {
    let availability, error, protocolVersion: String?
    let signedIn: Bool?
    let checkedAtMs: Int64?
    let tools, resources, resourceTemplates, prompts: [String: AppleCoreJSONValue]?

    private enum CodingKeys: String, CodingKey {
        case availability, error, tools, resources, prompts
        case protocolVersion = "protocol_version"
        case signedIn = "signed_in"
        case checkedAtMs = "checked_at_ms"
        case resourceTemplates = "resource_templates"
    }
}

nonisolated struct AppleCanonicalMCPServer: Codable, Equatable, Sendable {
    let id: String
    let displayName: String
    let enabled: Bool
    let configurationJSON: String
    let revision: Int64
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let deletedAtMs: Int64?
    /// Only what Core answered has one.
    var state: AppleMCPServerState?

    private enum CodingKeys: String, CodingKey {
        case id, enabled, revision
        case displayName = "display_name"
        case configurationJSON = "configuration_json"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
        case deletedAtMs = "deleted_at_ms"
    }
}

nonisolated extension AppleCanonicalMCPServer {
    init(from decoder: Decoder) throws {
        let row = try decoder.container(keyedBy: CodingKeys.self)
        id = try row.decode(String.self, forKey: .id)
        displayName = try row.decode(String.self, forKey: .displayName)
        enabled = try row.decode(Bool.self, forKey: .enabled)
        configurationJSON = try row.decode(String.self, forKey: .configurationJSON)
        revision = try row.decode(Int64.self, forKey: .revision)
        createdAtMs = try row.decode(Int64.self, forKey: .createdAtMs)
        updatedAtMs = try row.decode(Int64.self, forKey: .updatedAtMs)
        deletedAtMs = try row.decodeIfPresent(Int64.self, forKey: .deletedAtMs)
        state = try AppleMCPServerState(from: decoder)
    }
}

nonisolated struct AppleMCPSignIn: Decodable, Sendable { let id: String; let address: String? }

nonisolated struct AppleCanonicalModelProfile: Codable, Equatable, Sendable {
    let id: String
    let displayName: String
    let provider: String
    let modelName: String
    let runtime: String
    let sourceJSON: String
    let parametersJSON: String
    let selected: Bool
    let enabled: Bool
    let revision: Int64
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let deletedAtMs: Int64?
    /// Core's answer: it only makes pictures or videos, so nobody can chat with it.
    var onlyMedia: Bool?

    private enum CodingKeys: String, CodingKey {
        case id, provider, runtime, selected, enabled, revision
        case onlyMedia = "only_media"
        case displayName = "display_name"
        case modelName = "model_name"
        case sourceJSON = "source_json"
        case parametersJSON = "parameters_json"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
        case deletedAtMs = "deleted_at_ms"
    }

    init(
        id: String,
        displayName: String,
        provider: String,
        modelName: String,
        runtime: String,
        sourceJSON: String,
        parametersJSON: String,
        selected: Bool,
        enabled: Bool,
        revision: Int64,
        createdAtMs: Int64,
        updatedAtMs: Int64,
        deletedAtMs: Int64?
    ) {
        self.id = id
        self.displayName = displayName
        self.provider = provider
        self.modelName = modelName
        self.runtime = runtime
        self.sourceJSON = sourceJSON
        self.parametersJSON = parametersJSON
        self.selected = selected
        self.enabled = enabled
        self.revision = revision
        self.createdAtMs = createdAtMs
        self.updatedAtMs = updatedAtMs
        self.deletedAtMs = deletedAtMs
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(String.self, forKey: .id)
        modelName = try container.decodeIfPresent(String.self, forKey: .modelName) ?? id
        displayName = try container.decodeIfPresent(String.self, forKey: .displayName) ?? modelName
        provider = try container.decodeIfPresent(String.self, forKey: .provider) ?? "openai-compatible"
        runtime = try container.decodeIfPresent(String.self, forKey: .runtime) ?? "remote"
        sourceJSON = try container.decodeIfPresent(String.self, forKey: .sourceJSON) ?? "{}"
        parametersJSON = try container.decodeIfPresent(String.self, forKey: .parametersJSON) ?? "{}"
        selected = try container.decodeIfPresent(Bool.self, forKey: .selected) ?? false
        enabled = try container.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        revision = try container.decodeIfPresent(Int64.self, forKey: .revision) ?? 1
        createdAtMs = try container.decodeIfPresent(Int64.self, forKey: .createdAtMs) ?? 0
        updatedAtMs = try container.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? createdAtMs
        deletedAtMs = try container.decodeIfPresent(Int64.self, forKey: .deletedAtMs)
        onlyMedia = try container.decodeIfPresent(Bool.self, forKey: .onlyMedia)
    }
}

nonisolated struct AppleCanonicalMemoryRecord: Codable, Equatable, Sendable {
    let record: NativeSemanticMemory
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let lastUsedAtMs: Int64?
    let deletedAtMs: Int64?
    /// Where the profile page shows it, as decided by Core: `long_term`, `user_preferences` or nowhere.
    let profileSection: String?

    var id: String { record.id }

    private enum CodingKeys: String, CodingKey {
        case record
        case profileSection = "profile_section"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
        case lastUsedAtMs = "last_used_at_ms"
        case deletedAtMs = "deleted_at_ms"
    }
}

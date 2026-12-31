// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

// Parameters and connector contracts are consumed by the respective native readers.
#if os(macOS)
typealias AppleSourceParameter = AppleCoreJSONValue
typealias AppleSourceValidationContract = MacDataSourceContract
#else
typealias AppleSourceParameter = AppleCoreScalarJSON
typealias AppleSourceValidationContract = [String: AppleCoreScalarJSON]
#endif

nonisolated enum AppleCanonicalDataSourceKind: String, CaseIterable, Codable, Identifiable, Sendable {
    case http
    case localFile = "local_file"
    case localFolder = "local_folder"
    case directory
    case rss
    case sqlite
    case git
    case imap
    case platform
    case web
    case database
    case mcp
    case custom

    var id: String { rawValue }

    /// Canonical user-configurable connector kinds matching Rust Core & Web.
    static var userConfigurableKinds: [AppleCanonicalDataSourceKind] {
        [.localFile, .localFolder, .http, .rss, .sqlite, .git, .imap]
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = try container.decode(String.self).trimmingCharacters(in: .whitespacesAndNewlines)
        switch raw.lowercased() {
        case "http", "https", "url", "api", "rest", "webpage":
            self = .http
        case "localfile", "local_file", "file", "local":
            self = .localFile
        case "localfolder", "local_folder", "folder":
            self = .localFolder
        case "directory", "dir":
            self = .directory
        case "rss", "atom", "feed":
            self = .rss
        case "sqlite", "sqlite3":
            self = .sqlite
        case "git", "git_repo", "gitrepo", "repository":
            self = .git
        case "imap", "imaps", "gmail", "email":
            self = .imap
        case "platform", "system":
            self = .platform
        case "web":
            self = .web
        case "database", "db":
            self = .database
        case "mcp":
            self = .mcp
        default:
            self = .custom
        }
    }

    var isLocalPath: Bool {
        switch self {
        case .localFile, .localFolder, .directory, .sqlite, .git:
            return true
        case .http, .rss, .imap, .platform, .web, .database, .mcp, .custom:
            return false
        }
    }

    var isRemoteURL: Bool {
        switch self {
        case .http, .rss, .web:
            return true
        case .localFile, .localFolder, .directory, .sqlite, .git, .imap, .platform, .database, .mcp, .custom:
            return false
        }
    }
}

nonisolated enum AppleCanonicalDataSourceLocationKind: String, Codable, Sendable {
    case httpURL = "http_url"
    case localPath = "local_path"
    case platformResource = "platform_resource"
    case databaseReference = "database_reference"
    case mcpCapability = "mcp_capability"
    case opaqueReference = "opaque_reference"

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = try container.decode(String.self)
        self = Self(rawValue: raw) ?? .opaqueReference
    }
}

nonisolated struct AppleCanonicalDataSourceConfiguration: Codable, Equatable, Sendable {
    let connectorID: String
    let locationKind: AppleCanonicalDataSourceLocationKind
    let location: String
    let parameters: [String: AppleSourceParameter]
    let secretReferences: [String]

    private enum CodingKeys: String, CodingKey {
        case parameters, location
        case connectorID = "connector_id"
        case locationKind = "location_kind"
        case secretReferences = "secret_references"
    }
}

nonisolated enum AppleCanonicalDataSourceAuthorizationState: String, Codable, Sendable {
    case notRequired = "not_required"
    case notDetermined = "not_determined"
    case authorized
    case denied
    case restricted
    case unavailable
}

nonisolated struct AppleCanonicalDataSourceAuthorization: Codable, Equatable, Sendable {
    let state: AppleCanonicalDataSourceAuthorizationState
    let capability: String?
    let observedAtMs: Int64

    private enum CodingKeys: String, CodingKey {
        case state, capability
        case observedAtMs = "observed_at_ms"
    }
}

nonisolated struct AppleCanonicalDataSourceFreshnessPolicy: Codable, Equatable, Sendable {
    let maximumAgeMinutes: UInt64
    let allowStaleFallback: Bool

    private enum CodingKeys: String, CodingKey {
        case maximumAgeMinutes = "maximum_age_minutes"
        case allowStaleFallback = "allow_stale_fallback"
    }
}

nonisolated enum AppleCanonicalDataSourceLifecycle: String, Codable, Sendable {
    case draft
    case ready
    case disabled
    case failed
}

nonisolated enum AppleCanonicalDataSourceReadStatus: String, Codable, Sendable {
    case neverRead = "never_read"
    case pending
    case ready
    case empty
    case denied
    case unavailable
    case failed
}

nonisolated struct AppleCanonicalDataSourceContentReference: Codable, Equatable, Sendable {
    let uri: String
    let mimeType: String
    let byteCount: UInt64
    let contentVersion: String

    enum CodingKeys: String, CodingKey {
        case uri
        case mimeType = "mime_type"
        case byteCount = "byte_count"
        case contentVersion = "content_version"
    }
}

nonisolated struct AppleCanonicalDataSourceReadState: Codable, Equatable, Sendable {
    let status: AppleCanonicalDataSourceReadStatus
    let readToken: String?
    let contentReference: AppleCanonicalDataSourceContentReference?
    let observedAtMs: Int64?
    let schemaVersion: UInt32?
    let recordCount: UInt64?
    let diagnostic: String?
    let requestedAtMs: Int64?
    let completedAtMs: Int64?

    enum CodingKeys: String, CodingKey {
        case status, diagnostic
        case readToken = "read_token"
        case contentReference = "content_reference"
        case observedAtMs = "observed_at_ms"
        case schemaVersion = "schema_version"
        case recordCount = "record_count"
        case requestedAtMs = "requested_at_ms"
        case completedAtMs = "completed_at_ms"
    }
}

nonisolated enum AppleCanonicalDataSourceValidationStatus: String, Codable, Sendable {
    case notValidated = "not_validated"
    case pending
    case verified
    case verifiedEmpty = "verified_empty"
    case failed
}

nonisolated struct AppleCanonicalDataSourceValidation: Codable, Equatable, Sendable {
    let status: AppleCanonicalDataSourceValidationStatus
    let validationToken: String?
    let contract: AppleSourceValidationContract?
    let diagnostic: String?
    let attemptedAtMs: Int64?
    let completedAtMs: Int64?

    private enum CodingKeys: String, CodingKey {
        case status, contract, diagnostic
        case validationToken = "validation_token"
        case attemptedAtMs = "attempted_at_ms"
        case completedAtMs = "completed_at_ms"
    }
}

/// Built-in connector preset served from Rust Core (`data_source.list_presets`).
nonisolated struct AppleConnectorPreset: Decodable, Equatable, Hashable, Identifiable, Sendable {
    let id: String
    let name: String
    let kind: String
    let host: String
    let mailbox: String
    let authType: String?
    let helpUrl: String?
}

/// One use of a source, as Core lists it.
nonisolated struct AppleDataSourceUse: Decodable, Equatable, Identifiable, Sendable {
    let id, sourceID, sourceTitle, consumer: String
    /// Nil for an old record that did not say.
    let disclosedToCloud: Bool?
    let usedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case id, consumer, sourceID = "source_id", sourceTitle = "source_title"
        case disclosedToCloud = "disclosed_to_cloud", usedAtMs = "used_at_ms"
    }

    var usedAt: Date { Date(timeIntervalSince1970: Double(usedAtMs) / 1_000) }
    /// "Used in a chat".
    var place: String { ApplePermissionText(.current)("dataSources." + (consumer == "automation" ? "usedInAutomation" : "usedInChat")) }
    /// "Sent to a cloud model".
    var destination: String? {
        disclosedToCloud.map { ApplePermissionText(.current)("dataSources." + ($0 ? "sentToCloud" : "stayedLocal")) }
    }

    /// Core fills in the rest: when, by whom, and whether the model runs in the cloud. Only a source
    /// that the device provides itself, such as the calendar, needs a title.
    static func record(sourceID: String, title: String? = nil, conversationID: String?, model: String?) -> AppleDynamicRPCCommand {
        AppleDynamicRPCCommand(type: "record_usage", [
            "source_id": sourceID, "source_title": title, "conversation_id": conversationID, "model": model
        ])
    }
}

nonisolated enum AppleCanonicalDataSourceOverride: String, Codable, Sendable {
    case inherit
    case enabled
    case disabled
}

nonisolated struct AppleCanonicalDataSource: Codable, Equatable, Sendable {
    let id: String
    let name: String
    let kind: AppleCanonicalDataSourceKind
    let configuration: AppleCanonicalDataSourceConfiguration
    let accessPolicy: String
    let authorization: AppleCanonicalDataSourceAuthorization
    let validation: AppleCanonicalDataSourceValidation
    #if os(iOS)
    let readState: AppleCanonicalDataSourceReadState
    #else
    var readState: AppleCanonicalDataSourceReadState? = nil
    #endif
    let freshnessPolicy: AppleCanonicalDataSourceFreshnessPolicy
    let defaultEnabled: Bool
    let lifecycle: AppleCanonicalDataSourceLifecycle
    let capabilities: [String]
    let privacy: String
    let revision: Int64
    let lastSuccessfulReadAtMs: Int64?
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let deletedAtMs: Int64?

    enum CodingKeys: String, CodingKey {
        case id, name, kind, configuration, authorization, validation, lifecycle
        case capabilities, privacy, revision
        case accessPolicy = "access_policy"
        case freshnessPolicy = "freshness_policy"
        case defaultEnabled = "default_enabled"
        case readState = "read_state"
        case lastSuccessfulReadAtMs = "last_successful_read_at_ms"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
        case deletedAtMs = "deleted_at_ms"
    }
}

nonisolated struct AppleCanonicalDataSourceDraft: Codable, Sendable {
    let id: String
    let name: String
    let kind: AppleCanonicalDataSourceKind
    let configuration: AppleCanonicalDataSourceConfiguration
    let accessPolicy: String
    let authorization: AppleCanonicalDataSourceAuthorization
    let freshnessPolicy: AppleCanonicalDataSourceFreshnessPolicy
    let capabilities: [String]
    let privacy: String
    let createdAtMs: Int64
    let updatedAtMs: Int64

    private enum CodingKeys: String, CodingKey {
        case id, name, kind, configuration, authorization, capabilities, privacy
        case accessPolicy = "access_policy"
        case freshnessPolicy = "freshness_policy"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
    }
}

nonisolated struct AppleCanonicalDataSourceConfigurationUpdate: Codable, Sendable {
    let name: String
    let kind: AppleCanonicalDataSourceKind
    let configuration: AppleCanonicalDataSourceConfiguration
    let accessPolicy: String
    let authorization: AppleCanonicalDataSourceAuthorization
    let freshnessPolicy: AppleCanonicalDataSourceFreshnessPolicy
    let capabilities: [String]
    let privacy: String
    let updatedAtMs: Int64

    private enum CodingKeys: String, CodingKey {
        case name, kind, configuration, authorization, capabilities, privacy
        case accessPolicy = "access_policy"
        case freshnessPolicy = "freshness_policy"
        case updatedAtMs = "updated_at_ms"
    }
}

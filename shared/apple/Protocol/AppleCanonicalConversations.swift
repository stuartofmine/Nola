// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

nonisolated enum AppleExportBodyField: String, Codable, Sendable {
    case contentText = "content_text"
    case contentJSON = "content_json"
}

nonisolated struct AppleCanonicalPartOwner: Codable, Hashable, Sendable {
    let conversationID: String
    let messageID: String
    let partID: String
    enum CodingKeys: String, CodingKey {
        case conversationID = "conversation_id", messageID = "message_id", partID = "part_id"
    }
}

nonisolated struct ApplePartFieldFingerprint: Codable, Equatable, Sendable {
    let field: AppleExportBodyField
    let totalUTF8Bytes: UInt64
    let sha256: String
    enum CodingKeys: String, CodingKey {
        case field, sha256, totalUTF8Bytes = "total_utf8_bytes"
    }
}

nonisolated struct ApplePartDerivationSource: Codable, Equatable, Sendable {
    let owner: AppleCanonicalPartOwner
    let runID: String?
    let kind: String
    let state: String
    let fields: [ApplePartFieldFingerprint?]
    enum CodingKeys: String, CodingKey {
        case owner, kind, state, fields, runID = "run_id"
    }
}

nonisolated struct ApplePartDerivation: Codable, Equatable, Sendable {
    let version: UInt32
    let operationID: String
    let target: ApplePartDerivationSource
    let immediateSource: ApplePartDerivationSource
    let rootSource: ApplePartDerivationSource?
    enum CodingKeys: String, CodingKey {
        case version, target, operationID = "operation_id"
        case immediateSource = "immediate_source", rootSource = "root_source"
    }
}

nonisolated struct AppleCanonicalConversationPart: Codable, Equatable, Sendable {
    let id: String
    let kind: String
    let ordinal: Int64
    let state: String
    let contentText: String
    let contentJSON: String?
    var contentDigest: String? = nil
    let createdAtMs: Int64
    let updatedAtMs: Int64
    var derivation: ApplePartDerivation? = nil

    private enum CodingKeys: String, CodingKey {
        case id, kind, ordinal, state, derivation
        case contentText = "content_text"
        case contentJSON = "content_json"
        case contentDigest = "content_digest", createdAtMs = "created_at_ms", updatedAtMs = "updated_at_ms"
    }
}

extension AppleCanonicalConversationPart {
    nonisolated init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        id = try values.decode(String.self, forKey: .id)
        kind = try values.decode(String.self, forKey: .kind)
        ordinal = try values.decode(Int64.self, forKey: .ordinal)
        state = try values.decode(String.self, forKey: .state)
        contentText = try values.decode(String.self, forKey: .contentText)
        contentJSON = try values.decodeIfPresent(String.self, forKey: .contentJSON)
        contentDigest = try values.decodeIfPresent(String.self, forKey: .contentDigest)
        derivation = try values.decodeIfPresent(ApplePartDerivation.self, forKey: .derivation)
        createdAtMs = try values.decodeIfPresent(Int64.self, forKey: .createdAtMs) ?? 0
        updatedAtMs = try values.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? createdAtMs
    }
}

nonisolated struct AppleCanonicalConversationMessage: Codable, Equatable, Sendable {
    let id: String
    let runID: String?
    let role: String
    let status: String
    let ordinal: Int64
    let createdAtMs: Int64
    let completedAtMs: Int64?
    let parts: [AppleCanonicalConversationPart]

    private enum CodingKeys: String, CodingKey {
        case id, role, status, ordinal, parts
        case runID = "run_id"
        case createdAtMs = "created_at_ms"
        case completedAtMs = "completed_at_ms"
    }
}

nonisolated struct AppleCanonicalConversation: Codable, Equatable, Sendable {
    let id: String
    let title: String
    let revision: Int64
    var configurationRevision: Int64? = nil
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let settingsJSON: String?
    let messages: [AppleCanonicalConversationMessage]
    var sourceOverrides: [String: AppleCanonicalDataSourceOverride]? = nil

    enum CodingKeys: String, CodingKey {
        case id, title, revision, messages
        case sourceOverrides = "source_overrides"
        case configurationRevision = "configuration_revision"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
        case settingsJSON = "settings_json"
    }
}

nonisolated struct AppleCanonicalConversationSummary: Codable, Equatable, Sendable {
    let id: String
    let title: String
    let revision: Int64
    let createdAtMs: Int64
    let updatedAtMs: Int64

    var messageCount: Int64? = nil
    var isPinned: Bool? = nil
    var configurationRevision: Int64? = nil
    var settingsJSON: String? = nil
    var workspaceRoot: String? = nil
    var lastUserMessageAtMs: Int64? = nil
    var isArchived: Bool? = nil
    var idleSinceMs: Int64? = nil

    var shelf: AppleConversationShelf {
        AppleConversationShelf(isPinned: isPinned ?? false, isArchived: isArchived ?? false,
                               idleSinceMs: idleSinceMs ?? lastUserMessageAtMs ?? createdAtMs)
    }

    enum CodingKeys: String, CodingKey {
        case id, title, revision, isPinned, isArchived, idleSinceMs, configurationRevision
        case messageCount = "message_count"
        case settingsJSON = "settings_json"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
        case workspaceRoot = "workspace_root"
        case lastUserMessageAtMs = "last_user_message_at_ms"
    }
}

/// Which part of the list a conversation belongs to. Core decides: pinned and
/// archived exclude each other, and a new message takes a chat out of the archive.
nonisolated struct AppleConversationShelf: Codable, Hashable, Sendable {
    enum Change: Sendable {
        case pinned(Bool), archived(Bool)

        var patch: [String: Bool] {
            switch self { case .pinned(let on): ["isPinned": on]; case .archived(let on): ["isArchived": on] }
        }
    }

    var isPinned = false
    var isArchived = false
    /// Automatic archiving counts from here.
    var idleSinceMs: Int64 = 0

    func isFiled(days: Int, active: Bool, now: Date = .now) -> Bool {
        !isPinned && (isArchived || CorePresentationPolicy.isAutoArchived(
            days: days, pinned: isPinned, active: active,
            reference: Double(idleSinceMs) / 1_000, now: now.timeIntervalSince1970))
    }

    /// Shown at once. Core's answer replaces it.
    func applying(_ change: Change, now: Date = .now) -> Self {
        let nowMs = Int64(now.timeIntervalSince1970 * 1_000)
        return switch change {
        case .pinned(let on): Self(isPinned: on, isArchived: on ? false : isArchived, idleSinceMs: on && isArchived ? nowMs : idleSinceMs)
        case .archived(let on): Self(isPinned: on ? false : isPinned, isArchived: on, idleSinceMs: on ? idleSinceMs : nowMs)
        }
    }
}

nonisolated enum AppleCanonicalMessageIdentity {
    static func stableID(_ canonicalID: String?) -> UUID? {
        guard let canonicalID, !canonicalID.isEmpty else { return nil }
        return stableUUID(for: canonicalID)
    }

    static func stableUUID(for canonicalID: String) -> UUID {
        // Keep optimistic and persisted messages on the same SwiftUI list key.
        if let id = UUID(uuidString: canonicalID) { return id }
        let bytes = canonicalID.utf8
        let first = fnv1a64(bytes, basis: 0xcbf29ce484222325)
        let second = fnv1a64(bytes.reversed(), basis: 0x84222325cbf29ce4)
        var output = withUnsafeBytes(of: first.bigEndian, Array.init)
            + withUnsafeBytes(of: second.bigEndian, Array.init)
        output[6] = (output[6] & 0x0f) | 0x50
        output[8] = (output[8] & 0x3f) | 0x80
        return UUID(uuid: (
            output[0], output[1], output[2], output[3],
            output[4], output[5], output[6], output[7],
            output[8], output[9], output[10], output[11],
            output[12], output[13], output[14], output[15]
        ))
    }

    private static func fnv1a64<S: Sequence>(_ bytes: S, basis: UInt64) -> UInt64
    where S.Element == UInt8 {
        bytes.reduce(basis) { hash, byte in
            (hash ^ UInt64(byte)) &* 0x100000001b3
        }
    }
}

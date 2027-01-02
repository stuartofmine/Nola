// SPDX-License-Identifier: AGPL-3.0-only
// Shared wire types for the Core skill catalog and revision-checked edits.

import Foundation

nonisolated public enum AgentCoreSkillToolReference: Codable, Equatable, Hashable, Sendable {
    case builtin(toolName: String)
    case mcp(serverID: String, toolName: String)

    private enum CodingKeys: String, CodingKey {
        case provider
        case toolName = "tool_name"
        case serverID = "server_id"
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        switch try container.decode(String.self, forKey: .provider) {
        case "builtin":
            self = .builtin(toolName: try container.decode(String.self, forKey: .toolName))
        case "mcp":
            self = .mcp(
                serverID: try container.decode(String.self, forKey: .serverID),
                toolName: try container.decode(String.self, forKey: .toolName)
            )
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .provider,
                in: container,
                debugDescription: "Unknown Core capability provider"
            )
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .builtin(let toolName):
            try container.encode("builtin", forKey: .provider)
            try container.encode(toolName, forKey: .toolName)
        case .mcp(let serverID, let toolName):
            try container.encode("mcp", forKey: .provider)
            try container.encode(serverID, forKey: .serverID)
            try container.encode(toolName, forKey: .toolName)
        }
    }
}

nonisolated public enum AgentCoreSkillExecutionMode: String, Codable, Sendable {
    case inline, fork
}

nonisolated enum AppleCanonicalSkillSourceKind: String, Codable, Equatable, Sendable {
    case builtIn = "built_in"
    case user
}

/// Core sends the texts of a built-in Skill in every language. What the person wrote has no translation.
nonisolated enum AppleSkillText {
    static func shown(_ localized: [String: [String: String]]?, _ key: String, fallback: String) -> String {
        guard let copy = localized?[key] else { return fallback }
        let text = AppleExpertRoleTemplate.localized(copy, locale: .current)
        return text.isEmpty ? fallback : text
    }
}

nonisolated struct AppleCanonicalSkill: Codable, Equatable, Sendable {
    let id: String
    let source: AppleCanonicalSkillSourceKind
    let version: String
    let displayName: String
    let summary: String
    let category: String
    let instructionsRef: String
    let instructionsText: String
    let requiredTools: [AgentCoreSkillToolReference]
    let defaultMode: AgentCoreSkillExecutionMode?
    let enabled: Bool
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let deletedAtMs: Int64?
    /// Core's translations of a built-in text the user has not changed.
    var localized: [String: [String: String]]? = nil
    /// Which texts of a built-in Skill the person rewrote.
    var edited: [String]? = nil

    // Only presentation uses translations. Preserve the canonical text for edits and requests.
    var displayTitle: String { shownText("display_name", fallback: displayName) }
    var displaySummary: String { shownText("summary", fallback: summary) }

    private func shownText(_ key: String, fallback: String) -> String { AppleSkillText.shown(localized, key, fallback: fallback) }

    var gitHubSourceURL: URL? {
        source == .user && deletedAtMs == nil ? GitHubSkillSource.url(instructionsRef) : nil
    }

    private enum CodingKeys: String, CodingKey {
        case id, source, version, summary, category, enabled, localized, edited
        case displayName = "display_name"
        case instructionsRef = "instructions_ref"
        case instructionsText = "instructions_text"
        case requiredTools = "required_tools"
        case defaultMode = "default_mode"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
        case deletedAtMs = "deleted_at_ms"
    }
}

nonisolated struct AppleCanonicalSkillEditor: Codable, Equatable, Sendable {
    let record: AppleCanonicalSkill
    let revision: Int64
}

/// Every Skill of this device, the kinds they belong to, and how many built-in ones the person removed.
nonisolated struct AppleSkillCatalog: Decodable, Sendable {
    nonisolated struct Kind: Decodable, Hashable, Identifiable, Sendable {
        let id: String
        /// One of the icons that every Nola app shares.
        let icon: String
        let title: [String: String]
        var name: String { AppleExpertRoleTemplate.localized(title, locale: .current) }
        var symbol: String { Self.symbol(id) }

        static func symbol(_ id: String) -> String {
            switch id {
            case "documents": "doc.text"
            case "data-analysis": "chart.xyaxis.line"
            case "design-presentations": "paintbrush"
            case "communication": "bubble.left.and.bubble.right"
            case "planning-automation": "calendar.badge.clock"
            case "knowledge-research": "books.vertical"
            case "workspace": "hammer"
            default: "shippingbox"
            }
        }
    }

    let skills: [AppleCanonicalSkill]
    let categories: [Kind]
    let removedBuiltIns: Int

    private enum CodingKeys: String, CodingKey { case skills, categories, removedBuiltIns = "removed_built_ins" }
}

/// Every Skill that a chat in one folder can use: the saved ones, those in folders and those of plugins.
nonisolated struct AppleSkillLibrary: Decodable, Sendable {
    nonisolated struct Skill: Decodable, Identifiable, Sendable {
        let id, name, description, source, category: String
        let enabled: Bool
        /// Only a saved Skill has a record. The others are files.
        let recordID, pluginID, path: String?
        let localized: [String: [String: String]]?
        var title: String { AppleSkillText.shown(localized, "display_name", fallback: name) }
        var summary: String { AppleSkillText.shown(localized, "summary", fallback: description) }
        var isBuiltIn: Bool { source == "builtin" }

        private enum CodingKeys: String, CodingKey {
            case id, name, description, source, category, enabled, localized, path, recordID = "record_id", pluginID = "plugin_id"
        }
    }

    let skills: [Skill]
    let categories: [AppleSkillCatalog.Kind]
    let removedBuiltIns: Int

    /// The Skills that a chat or a task can use now, by kind.
    var usable: [(kind: AppleSkillCatalog.Kind, skills: [Skill])] {
        categories.compactMap { kind in
            let members = skills.filter { $0.enabled && $0.category == kind.id }
            return members.isEmpty ? nil : (kind, members)
        }
    }

    private enum CodingKeys: String, CodingKey { case skills, categories, removedBuiltIns = "removed_built_ins" }
}

/// Where a Skill from GitHub came from, out of the reference Core keeps with it.
nonisolated enum GitHubSkillSource {
    static func url(_ reference: String?) -> URL? {
        let prefix = "nola://github-skills/"
        guard let reference, reference.hasPrefix(prefix) else { return nil }
        return URL(string: "https://github.com/" + String(reference.dropFirst(prefix.count)))
    }
}

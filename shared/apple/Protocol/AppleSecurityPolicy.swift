// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

nonisolated private func policyText(_ key: String, _ fallback: String) -> String {
    #if os(macOS)
    let key = "mac." + key
    #endif
    let localized = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    return localized == key ? Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil) : localized
}

nonisolated enum AppleDataTrustTier: String, CaseIterable, Identifiable, Codable, Sendable {
    case localTrusted = "local_trusted"
    case controlledCloud = "controlled_cloud"
    case strictIsolated = "strict_isolated"

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .strictIsolated
    }

    var id: String { rawValue }

    var title: String {
        switch self {
        case .localTrusted:
            return policyText("settings.permissions.tier.local_trusted", "Local Trusted")
        case .controlledCloud:
            return policyText("settings.permissions.tier.controlled_cloud", "Controlled Cloud")
        case .strictIsolated:
            return policyText("settings.permissions.tier.strict_isolated", "Strict Isolated")
        }
    }

    var detail: String {
        switch self {
        case .localTrusted:
            return policyText(
                "settings.permissions.tier.local_trusted.detail",
                "Workspace files, all memories, and local data sources. Credentials redacted."
            )
        case .controlledCloud:
            return policyText(
                "settings.permissions.tier.controlled_cloud.detail",
                "Workspace files, non-sensitive memories, and cloud-approved sources with PII redaction."
            )
        case .strictIsolated:
            return policyText(
                "settings.permissions.tier.strict_isolated.detail",
                "Current conversation text only. Blocks memory, data sources, and file uploads."
            )
        }
    }
}

nonisolated enum ApplePiiRedactionMode: String, CaseIterable, Identifiable, Codable, Sendable {
    case auto
    case always
    case never

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .auto
    }

    var id: String { rawValue }

    var title: String {
        switch self {
        case .auto:
            return policyText("settings.permissions.pii.auto", "Automatic (Cloud Only)")
        case .always:
            return policyText("settings.permissions.pii.always", "Always Redact")
        case .never:
            return policyText("settings.permissions.pii.never", "Never")
        }
    }
}

nonisolated enum AppleUnifiedPermissionProfile: String, CaseIterable, Identifiable, Codable, Sendable {
    case cautious = "cautious"
    case workspaceAuto = "workspace_auto"
    case allowAll = "allow_all"

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .cautious
    }

    var id: String { rawValue }

    var title: String {
        switch self {
        case .cautious:
            return policyText("settings.permissions.profile.cautious", "Cautious")
        case .workspaceAuto:
            return policyText("settings.permissions.profile.workspace_auto", "Workspace Auto")
        case .allowAll:
            return policyText("settings.permissions.profile.allow_all", "Allow All")
        }
    }

    var detail: String {
        switch self {
        case .cautious:
            return policyText(
                "settings.permissions.profile.cautious.detail",
                "Ask before file edits, shell commands, or network actions."
            )
        case .workspaceAuto:
            return policyText(
                "settings.permissions.profile.workspace_auto.detail",
                "Allow in-workspace edits and sandboxed commands; ask on sensitive paths or external actions."
            )
        case .allowAll:
            return policyText(
                "settings.permissions.profile.allow_all.detail",
                "Allow tool operations without prompting unless explicitly denied by a domain policy."
            )
        }
    }
}

nonisolated enum AppleToolDomainDecision: String, CaseIterable, Identifiable, Codable, Sendable {
    case allow
    case ask
    case deny

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .ask
    }

    var id: String { rawValue }

    var title: String {
        switch self {
        case .allow:
            return policyText("settings.permissions.decision.allow", "Allow")
        case .ask:
            return policyText("settings.permissions.decision.ask", "Ask")
        case .deny:
            return policyText("settings.permissions.decision.deny", "Deny")
        }
    }
}

nonisolated enum AppleToolCapabilityDomain: String, CaseIterable, Identifiable, Sendable {
    case files = "files"
    case shell = "shell"
    case network = "network"
    case mcp = "mcp"
    case browserDesktop = "browser_desktop"
    case externalAgents = "external_agents"

    var id: String { rawValue }

    var symbol: String {
        switch self {
        case .files: return "doc.text"
        case .shell: return "terminal"
        case .network: return "globe"
        case .mcp: return "puzzlepiece.extension"
        case .browserDesktop: return "macwindow"
        case .externalAgents: return "cpu"
        }
    }

    var title: String {
        switch self {
        case .files:
            return policyText("settings.permissions.domain.files", "Files")
        case .shell:
            return policyText("settings.permissions.domain.shell", "Shell & Terminal")
        case .network:
            return policyText("settings.permissions.domain.network", "Network & Web")
        case .mcp:
            return policyText("settings.permissions.domain.mcp", "MCP & External Services")
        case .browserDesktop:
            return policyText("settings.permissions.domain.browser_desktop", "Browser & Desktop")
        case .externalAgents:
            return policyText("settings.permissions.domain.external_agents", "External Agents")
        }
    }

    var detail: String {
        switch self {
        case .files:
            return policyText("settings.permissions.domain.files.detail", "Read, create, and modify workspace files.")
        case .shell:
            return policyText("settings.permissions.domain.shell.detail", "Execute terminal commands and local developer scripts.")
        case .network:
            return policyText("settings.permissions.domain.network.detail", "Web search, page fetches, and remote HTTP requests.")
        case .mcp:
            return policyText("settings.permissions.domain.mcp.detail", "Invoke tools exposed by connected MCP servers.")
        case .browserDesktop:
            return policyText("settings.permissions.domain.browser_desktop.detail", "Automate browser tabs and desktop controls.")
        case .externalAgents:
            return policyText("settings.permissions.domain.external_agents.detail", "Delegate turns to Codex, Claude Code, Antigravity, or OpenCode.")
        }
    }
}

nonisolated struct AppleSecurityConnectionTrustEntry: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let displayName: String
    var trustTier: AppleDataTrustTier
}

nonisolated struct AppleSecurityDataSourceDisclosure: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    var privacy: String
    var allowCloudContext: Bool {
        get { privacy == "allow-cloud-context" }
        set { privacy = newValue ? "allow-cloud-context" : "local-only" }
    }
}

nonisolated struct AppleSavedPermissionRule: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let action: String
    let toolPattern: String
    let resourcePattern: String?
}

/// Only a complete Core snapshot can replace the read-only loading state.
nonisolated struct AppleSecurityPolicyState: Equatable, Sendable {
    var defaultPermissionProfile: AppleUnifiedPermissionProfile = .workspaceAuto
    var piiRedactionMode: ApplePiiRedactionMode = .auto
    var memoryAutoRecall = true
    var retrievalEnabled = true
    var localDevToolsEnabled = true
    var domainDecisions: [AppleToolCapabilityDomain: AppleToolDomainDecision] = [:]
    var connectionTrustTiers: [AppleSecurityConnectionTrustEntry] = []
    var dataSourceDisclosures: [AppleSecurityDataSourceDisclosure] = []
    var savedRules: [AppleSavedPermissionRule] = []
    var bashPrefixes: [String] = []
    var usingLocalFallback = true

    private struct Snapshot: Decodable {
        let schemaVersion: Int
        let dataBoundary: Boundary
        let toolPolicy: Tools
        let savedRules: Rules
    }

    private struct Boundary: Decodable {
        let piiRedactionMode: ApplePiiRedactionMode
        let autoRecallMemoryDefault: Bool
        let retrievalDefault: Retrieval
        let connections: [AppleSecurityConnectionTrustEntry]
        let dataSources: [AppleSecurityDataSourceDisclosure]
    }

    private struct Retrieval: Decodable {
        let mode: String?
        let enabled: Bool?
    }

    private struct Tools: Decodable {
        let defaultPermissionProfile: AppleUnifiedPermissionProfile
        let enableLocalDevTools: Bool
        let domainPolicies: [String: AppleToolDomainDecision]
    }

    private struct Rules: Decodable {
        let permissionRules: [AppleSavedPermissionRule]
        let bashPrefixes: [String]
    }

    static func decode(from data: Data) -> Self? {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        guard let snapshot = try? decoder.decode(Snapshot.self, from: data),
              snapshot.schemaVersion == 1 else { return nil }
        let boundary = snapshot.dataBoundary
        let retrieval = boundary.retrievalDefault
        var decisions: [AppleToolCapabilityDomain: AppleToolDomainDecision] = [:]
        for domain in AppleToolCapabilityDomain.allCases {
            guard let decision = snapshot.toolPolicy.domainPolicies[domain.rawValue] else { return nil }
            decisions[domain] = decision
        }
        return Self(
            defaultPermissionProfile: snapshot.toolPolicy.defaultPermissionProfile,
            piiRedactionMode: boundary.piiRedactionMode,
            memoryAutoRecall: boundary.autoRecallMemoryDefault,
            retrievalEnabled: retrieval.mode.map { !["off", "disabled", "never"].contains($0.lowercased()) }
                ?? retrieval.enabled ?? true,
            localDevToolsEnabled: snapshot.toolPolicy.enableLocalDevTools,
            domainDecisions: decisions,
            connectionTrustTiers: boundary.connections,
            dataSourceDisclosures: boundary.dataSources,
            savedRules: snapshot.savedRules.permissionRules,
            bashPrefixes: snapshot.savedRules.bashPrefixes,
            usingLocalFallback: false
        )
    }
}

struct AppleConnectionTrustSection: View {
    let entries: [AppleSecurityConnectionTrustEntry]
    let update: (String, AppleDataTrustTier) -> Void

    var body: some View {
        if !entries.isEmpty {
            Section {
                ForEach(entries) { entry in
                    Picker(entry.displayName, selection: Binding(
                        get: { entry.trustTier },
                        set: { update(entry.id, $0) }
                    )) {
                        ForEach(AppleDataTrustTier.allCases) { tier in
                            Text(tier.title).tag(tier)
                        }
                    }
                }
            } header: {
                Text(policyText("settings.permissions.section.trust_tiers", "Model & External Agent Data Trust"))
            } footer: {
                Text(policyText(
                    "settings.permissions.trust_tiers.detail",
                    "Control what local context each model connection or external agent is allowed to receive."
                ))
            }
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

nonisolated private func words(_ key: String) -> String { ApplePermissionText(.current)(key) }

nonisolated enum AppleDataTrustTier: String, CaseIterable, Identifiable, Codable, Sendable {
    case localTrusted = "local_trusted"
    case controlledCloud = "controlled_cloud"
    case strictIsolated = "strict_isolated"

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .strictIsolated
    }

    var id: String { rawValue }
    var title: String { words("trustTier." + rawValue) }
    var detail: String { words("trustTierDesc." + rawValue) }
}

nonisolated enum ApplePiiRedactionMode: String, CaseIterable, Identifiable, Codable, Sendable {
    case auto, always, never

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .auto
    }

    var id: String { rawValue }
    var title: String { words("pii." + rawValue) }
}

nonisolated enum AppleToolDomainDecision: String, CaseIterable, Identifiable, Codable, Sendable {
    case allow, ask, deny

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .ask
    }

    var id: String { rawValue }
    var title: String { words("decision." + rawValue) }
}

nonisolated enum AppleToolCapabilityDomain: String, CaseIterable, Identifiable, Sendable {
    case files, shell, network, mcp
    case browserDesktop = "browser_desktop"
    case externalAgents = "external_agents"

    var id: String { rawValue }
    var title: String { words("domain." + rawValue) }
    var detail: String { words("domainDesc." + rawValue) }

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
    /// What the rule covers. A connected computer with an older version sends only the pattern.
    let covers: Coverage?

    struct Coverage: Decodable, Equatable, Sendable {
        let subject: String?
        let prefix, outsideSandbox, oneChat: Bool
        let workspace, automation, toolDomain: String?
    }

    var toolTitle: String {
        covers?.toolDomain.map { words("domain." + $0) } ?? AppleToolDisplayName.localized(toolPattern) ?? toolPattern
    }
    var subject: String? {
        guard let covers else { return resourcePattern }
        return covers.subject.map { covers.prefix ? $0 + " …" : $0 }
    }
    var scope: String {
        [action == "allow" ? nil : actionTitle, covers?.outsideSandbox == true ? words("rules.outsideSandbox") : nil,
         covers?.oneChat == true ? words("rules.oneChat") : nil,
         covers?.automation.map { words("rules.automation") + " · " + $0 }, covers?.workspace].compactMap { $0 }.joined(separator: " · ")
    }

    /// Core writes an action that a client may not know yet.
    var actionTitle: String { ["allow", "ask", "deny"].contains(action) ? words("rules.action." + action) : action }
}

/// Exactly what Core reports. The page shows nothing to change until it has this.
nonisolated struct AppleSecurityPolicyState: Equatable, Sendable {
    var defaultPermissionProfile: ApplePermissionMode
    var piiRedactionMode: ApplePiiRedactionMode
    var memoryAutoRecall: Bool
    var localDevToolsEnabled: Bool
    var domainDecisions: [AppleToolCapabilityDomain: AppleToolDomainDecision]
    /// What may be offered for each type of tool.
    let domainChoices: [AppleToolCapabilityDomain: [AppleToolDomainDecision]]
    var connectionTrustTiers: [AppleSecurityConnectionTrustEntry]
    var dataSourceDisclosures: [AppleSecurityDataSourceDisclosure]
    var savedRules: [AppleSavedPermissionRule]
    var bashPrefixes: [String]

    private struct Snapshot: Decodable {
        let schemaVersion: Int
        let dataBoundary: Boundary
        let toolPolicy: Tools
        let savedRules: Rules
    }

    private struct Boundary: Decodable {
        let piiRedactionMode: ApplePiiRedactionMode
        let autoRecallMemoryDefault: Bool
        let connections: [AppleSecurityConnectionTrustEntry]
        let dataSources: [AppleSecurityDataSourceDisclosure]
    }

    private struct Tools: Decodable {
        let defaultPermissionProfile: ApplePermissionMode
        let enableLocalDevTools: Bool
        let domainPolicies: [String: AppleToolDomainDecision]
        /// A connected computer with an older version does not send it.
        let domainChoices: [String: [AppleToolDomainDecision]]?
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
        let (boundary, tools) = (snapshot.dataBoundary, snapshot.toolPolicy)
        var decisions: [AppleToolCapabilityDomain: AppleToolDomainDecision] = [:]
        var choices: [AppleToolCapabilityDomain: [AppleToolDomainDecision]] = [:]
        for domain in AppleToolCapabilityDomain.allCases {
            guard let decision = tools.domainPolicies[domain.rawValue] else { return nil }
            decisions[domain] = decision
            choices[domain] = tools.domainChoices?[domain.rawValue] ?? AppleToolDomainDecision.allCases
        }
        return Self(
            defaultPermissionProfile: tools.defaultPermissionProfile,
            piiRedactionMode: boundary.piiRedactionMode,
            memoryAutoRecall: boundary.autoRecallMemoryDefault,
            localDevToolsEnabled: tools.enableLocalDevTools,
            domainDecisions: decisions,
            domainChoices: choices,
            connectionTrustTiers: boundary.connections,
            dataSourceDisclosures: boundary.dataSources,
            savedRules: snapshot.savedRules.permissionRules,
            bashPrefixes: snapshot.savedRules.bashPrefixes
        )
    }
}

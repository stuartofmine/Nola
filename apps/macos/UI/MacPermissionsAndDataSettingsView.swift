// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Unified macOS Settings tab for Permissions & Data Access Control
//   (Data Boundary, Tool Permissions, and Saved Rules) backed by Rust Core
//   `security_policy_get` / `security_policy_patch` / `security_policy_revoke_rule`.

import SwiftUI

nonisolated private func permText(_ key: String, _ fallback: String) -> String {
    let localized = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    if localized != key { return localized }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

// MARK: - Canonical Wire Models

nonisolated enum MacDataTrustTier: String, CaseIterable, Identifiable, Codable, Sendable {
    case localTrusted = "local_trusted"
    case controlledCloud = "controlled_cloud"
    case strictIsolated = "strict_isolated"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .localTrusted:
            return permText("mac.settings.permissions.tier.local_trusted", "Local Trusted")
        case .controlledCloud:
            return permText("mac.settings.permissions.tier.controlled_cloud", "Controlled Cloud")
        case .strictIsolated:
            return permText("mac.settings.permissions.tier.strict_isolated", "Strict Isolated")
        }
    }

    var detail: String {
        switch self {
        case .localTrusted:
            return permText(
                "mac.settings.permissions.tier.local_trusted.detail",
                "Workspace files, all memories, and local data sources. Credentials redacted."
            )
        case .controlledCloud:
            return permText(
                "mac.settings.permissions.tier.controlled_cloud.detail",
                "Workspace files, non-sensitive memories, and cloud-approved sources with PII redaction."
            )
        case .strictIsolated:
            return permText(
                "mac.settings.permissions.tier.strict_isolated.detail",
                "Current conversation text only. Blocks memory, data sources, and file uploads."
            )
        }
    }
}

nonisolated enum MacPiiRedactionMode: String, CaseIterable, Identifiable, Codable, Sendable {
    case auto
    case always
    case never

    var id: String { rawValue }

    var title: String {
        switch self {
        case .auto:
            return permText("mac.settings.permissions.pii.auto", "Automatic (Cloud Only)")
        case .always:
            return permText("mac.settings.permissions.pii.always", "Always Redact")
        case .never:
            return permText("mac.settings.permissions.pii.never", "Never")
        }
    }
}

nonisolated enum MacUnifiedPermissionProfile: String, CaseIterable, Identifiable, Codable, Sendable {
    case cautious = "cautious"
    case workspaceAuto = "workspace_auto"
    case allowAll = "allow_all"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .cautious:
            return permText("mac.settings.permissions.profile.cautious", "Cautious")
        case .workspaceAuto:
            return permText("mac.settings.permissions.profile.workspace_auto", "Workspace Auto")
        case .allowAll:
            return permText("mac.settings.permissions.profile.allow_all", "Allow All")
        }
    }

    var detail: String {
        switch self {
        case .cautious:
            return permText(
                "mac.settings.permissions.profile.cautious.detail",
                "Ask before file edits, shell commands, or network actions."
            )
        case .workspaceAuto:
            return permText(
                "mac.settings.permissions.profile.workspace_auto.detail",
                "Allow in-workspace edits and sandboxed commands; ask on sensitive paths or external actions."
            )
        case .allowAll:
            return permText(
                "mac.settings.permissions.profile.allow_all.detail",
                "Allow tool operations without prompting unless explicitly denied by a domain policy."
            )
        }
    }
}

nonisolated enum MacToolDomainDecision: String, CaseIterable, Identifiable, Codable, Sendable {
    case allow
    case ask
    case deny

    var id: String { rawValue }

    var title: String {
        switch self {
        case .allow:
            return permText("mac.settings.permissions.decision.allow", "Allow")
        case .ask:
            return permText("mac.settings.permissions.decision.ask", "Ask")
        case .deny:
            return permText("mac.settings.permissions.decision.deny", "Deny")
        }
    }
}

nonisolated enum MacToolCapabilityDomain: String, CaseIterable, Identifiable, Sendable {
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
            return permText("mac.settings.permissions.domain.files", "Files")
        case .shell:
            return permText("mac.settings.permissions.domain.shell", "Shell & Terminal")
        case .network:
            return permText("mac.settings.permissions.domain.network", "Network & Web")
        case .mcp:
            return permText("mac.settings.permissions.domain.mcp", "MCP & External Services")
        case .browserDesktop:
            return permText("mac.settings.permissions.domain.browser_desktop", "Browser & Desktop")
        case .externalAgents:
            return permText("mac.settings.permissions.domain.external_agents", "External Agents")
        }
    }

    var detail: String {
        switch self {
        case .files:
            return permText("mac.settings.permissions.domain.files.detail", "Read, create, and modify workspace files.")
        case .shell:
            return permText("mac.settings.permissions.domain.shell.detail", "Execute terminal commands and local developer scripts.")
        case .network:
            return permText("mac.settings.permissions.domain.network.detail", "Web search, page fetches, and remote HTTP requests.")
        case .mcp:
            return permText("mac.settings.permissions.domain.mcp.detail", "Invoke tools exposed by connected MCP servers.")
        case .browserDesktop:
            return permText("mac.settings.permissions.domain.browser_desktop.detail", "Automate browser tabs and macOS desktop controls.")
        case .externalAgents:
            return permText("mac.settings.permissions.domain.external_agents.detail", "Delegate turns to Codex, Claude Code, Antigravity, or OpenCode.")
        }
    }
}

nonisolated struct MacSecurityConnectionTrustEntry: Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let kind: String
    var trustTier: MacDataTrustTier
}

nonisolated struct MacSecurityDataSourceDisclosure: Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    var allowCloudContext: Bool
}

nonisolated struct MacSavedPermissionRule: Identifiable, Equatable, Sendable {
    let id: String
    let scope: String
    let action: String
    let toolPattern: String
    let resourcePattern: String?
}

nonisolated struct MacSecurityPolicyState: Equatable, Sendable {
    var defaultPermissionProfile: MacUnifiedPermissionProfile = .workspaceAuto
    var piiRedactionMode: MacPiiRedactionMode = .auto
    var memoryAutoRecall: Bool = false
    var retrievalEnabled: Bool = true
    var localDevToolsEnabled: Bool = true
    var domainDecisions: [MacToolCapabilityDomain: MacToolDomainDecision] = [
        .files: .ask,
        .shell: .ask,
        .network: .allow,
        .mcp: .ask,
        .browserDesktop: .ask,
        .externalAgents: .ask,
    ]
    var connectionTrustTiers: [MacSecurityConnectionTrustEntry] = [
        .init(id: "external:codex", name: "Codex", kind: "external_agent", trustTier: .controlledCloud),
        .init(id: "external:claude_code", name: "Claude Code", kind: "external_agent", trustTier: .controlledCloud),
        .init(id: "external:antigravity", name: "Antigravity", kind: "external_agent", trustTier: .controlledCloud),
        .init(id: "external:opencode", name: "OpenCode", kind: "external_agent", trustTier: .controlledCloud),
    ]
    var dataSourceDisclosures: [MacSecurityDataSourceDisclosure] = []
    var savedRules: [MacSavedPermissionRule] = []
    var bashPrefixes: [String] = []
    var usingLocalFallback: Bool = false

    @MainActor
    static func localFallback() -> MacSecurityPolicyState {
        var state = MacSecurityPolicyState()
        let storedProfile = MacAssistantPreferences.defaultPermissionProfile
        state.defaultPermissionProfile = MacUnifiedPermissionProfile(rawValue: storedProfile) ?? .cautious
        state.memoryAutoRecall = MacAssistantPreferences.memoryEnabled
        state.retrievalEnabled = MacAssistantPreferences.retrievalEnabled
        state.usingLocalFallback = true
        return state
    }

    static func decode(from data: Data) -> MacSecurityPolicyState? {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        var state = MacSecurityPolicyState()
        let dataBoundary = root["data_boundary"] as? [String: Any]
        let toolPolicy = root["tool_policy"] as? [String: Any]
        let savedRulesObj = root["saved_rules"] as? [String: Any]

        // Tool policy
        if let rawProfile = toolPolicy?["default_permission_profile"] as? String
            ?? root["default_permission_profile"] as? String
            ?? root["permission_profile"] as? String,
           let parsed = MacUnifiedPermissionProfile(rawValue: rawProfile) {
            state.defaultPermissionProfile = parsed
        }
        if let localDev = toolPolicy?["enable_local_dev_tools"] as? Bool
            ?? root["enable_local_dev_tools"] as? Bool
            ?? root["local_dev_tools_enabled"] as? Bool {
            state.localDevToolsEnabled = localDev
        }
        if let matrix = toolPolicy?["domain_policies"] as? [String: String]
            ?? root["domain_policies"] as? [String: String]
            ?? root["tool_domains"] as? [String: String] {
            for domain in MacToolCapabilityDomain.allCases {
                if let raw = matrix[domain.rawValue], let decision = MacToolDomainDecision(rawValue: raw) {
                    state.domainDecisions[domain] = decision
                }
            }
        }

        // Data boundary
        if let rawPii = dataBoundary?["pii_redaction_mode"] as? String
            ?? root["pii_redaction_mode"] as? String,
           let parsed = MacPiiRedactionMode(rawValue: rawPii) {
            state.piiRedactionMode = parsed
        }
        if let recall = dataBoundary?["auto_recall_memory_default"] as? Bool
            ?? root["auto_recall_memory_default"] as? Bool
            ?? root["memory_auto_recall"] as? Bool
            ?? root["auto_recall_memory"] as? Bool {
            state.memoryAutoRecall = recall
        }
        if let retrievalObj = dataBoundary?["retrieval_default"] as? [String: Any]
            ?? root["retrieval_default"] as? [String: Any] {
            if let mode = retrievalObj["mode"] as? String {
                let lowered = mode.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                state.retrievalEnabled = lowered != "off" && lowered != "disabled" && lowered != "never"
            } else if let enabled = retrievalObj["enabled"] as? Bool {
                state.retrievalEnabled = enabled
            }
        } else if let retrieval = dataBoundary?["retrieval_default"] as? Bool
            ?? root["retrieval_default"] as? Bool
            ?? root["retrieval_enabled"] as? Bool {
            state.retrievalEnabled = retrieval
        }

        if let trustList = dataBoundary?["connections"] as? [[String: Any]]
            ?? root["connections"] as? [[String: Any]], !trustList.isEmpty {
            let entries: [MacSecurityConnectionTrustEntry] = trustList.compactMap { item in
                guard let id = item["id"] as? String else { return nil }
                let name = (item["display_name"] as? String)
                    ?? (item["name"] as? String)
                    ?? Self.displayNameForTrustKey(id)
                let kind = (item["kind"] as? String)
                    ?? (id.hasPrefix("external:") ? "external_agent" : "connection")
                let tier = (item["trust_tier"] as? String).flatMap(MacDataTrustTier.init(rawValue:)) ?? .controlledCloud
                return .init(id: id, name: name, kind: kind, trustTier: tier)
            }
            if !entries.isEmpty {
                state.connectionTrustTiers = entries
            }
        } else if let trustMap = dataBoundary?["connection_trust_tiers"] as? [String: String]
            ?? root["connection_trust_tiers"] as? [String: String], !trustMap.isEmpty {
            var entries: [MacSecurityConnectionTrustEntry] = []
            for (key, rawTier) in trustMap.sorted(by: { $0.key < $1.key }) {
                let tier = MacDataTrustTier(rawValue: rawTier) ?? .controlledCloud
                let displayName = Self.displayNameForTrustKey(key)
                let kind = key.hasPrefix("external:") ? "external_agent" : "connection"
                entries.append(.init(id: key, name: displayName, kind: kind, trustTier: tier))
            }
            if !entries.isEmpty {
                state.connectionTrustTiers = entries
            }
        }
        if let sources = dataBoundary?["data_sources"] as? [[String: Any]]
            ?? root["data_sources"] as? [[String: Any]] {
            state.dataSourceDisclosures = sources.compactMap { item in
                guard let id = item["id"] as? String else { return nil }
                let name = (item["name"] as? String) ?? id
                let policy = (item["privacy"] as? String)
                    ?? (item["cloud_disclosure"] as? String)
                    ?? (item["disclosure"] as? String)
                let allowCloud = (item["allow_cloud_context"] as? Bool)
                    ?? (policy == "allow-cloud-context" || policy == "allow_cloud_context")
                return .init(id: id, name: name, allowCloudContext: allowCloud)
            }
        } else if let sourceMap = dataBoundary?["data_source_privacy"] as? [String: String]
            ?? root["data_source_privacy"] as? [String: String]
            ?? root["data_source_disclosures"] as? [String: String] {
            state.dataSourceDisclosures = sourceMap.sorted(by: { $0.key < $1.key }).map { key, value in
                .init(
                    id: key,
                    name: key,
                    allowCloudContext: value == "allow-cloud-context" || value == "allow_cloud_context"
                )
            }
        }

        // Saved rules
        if let rules = savedRulesObj?["permission_rules"] as? [[String: Any]]
            ?? root["permission_rules"] as? [[String: Any]]
            ?? root["saved_rules"] as? [[String: Any]] {
            state.savedRules = rules.enumerated().map { index, item in
                let id = (item["id"] as? String) ?? "rule-\(index)"
                let scope = (item["scope"] as? String) ?? (item["source"] as? String) ?? "user"
                let action = (item["action"] as? String) ?? "allow"
                let tool = (item["tool_pattern"] as? String) ?? (item["tool"] as? String) ?? "*"
                let resource = item["resource_pattern"] as? String ?? item["resource"] as? String
                return MacSavedPermissionRule(
                    id: id,
                    scope: scope,
                    action: action,
                    toolPattern: tool,
                    resourcePattern: resource
                )
            }
        }
        if let prefixes = savedRulesObj?["bash_prefixes"] as? [String]
            ?? root["bash_prefixes"] as? [String] {
            state.bashPrefixes = prefixes
        }
        state.usingLocalFallback = false
        return state
    }

    private static func displayNameForTrustKey(_ key: String) -> String {
        switch key {
        case "external:codex": return "Codex"
        case "external:claude_code": return "Claude Code"
        case "external:antigravity": return "Antigravity"
        case "external:opencode": return "OpenCode"
        default: return key
        }
    }
}

// MARK: - View

private enum MacPermissionsTab: String, CaseIterable, Identifiable {
    case dataBoundary
    case toolPermissions
    case savedRules

    var id: String { rawValue }

    var title: String {
        switch self {
        case .dataBoundary:
            return permText("mac.settings.permissions.tab.data_boundary", "Data Boundary")
        case .toolPermissions:
            return permText("mac.settings.permissions.tab.tool_permissions", "Tool Permissions")
        case .savedRules:
            return permText("mac.settings.permissions.tab.saved_rules", "Saved Rules")
        }
    }
}

struct MacPermissionsAndDataSettingsView: View {
    @State private var selectedTab: MacPermissionsTab = .dataBoundary
    @State private var policy = MacSecurityPolicyState.localFallback()
    @State private var isLoading = false
    @State private var errorMessage: String?
    @State private var newBashPrefix = ""
    @State private var pendingMutationTask: Task<Void, Never>?

    var body: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 10) {
                Picker("", selection: $selectedTab) {
                    ForEach(MacPermissionsTab.allCases) { tab in
                        Text(tab.title).tag(tab)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .accessibilityIdentifier("settings.permissions.tab_picker")

                if let errorMessage {
                    MacInlineNotice(
                        title: permText("mac.settings.permissions.error.title", "Could not sync security policy"),
                        message: errorMessage,
                        kind: .failure,
                        dismiss: { self.errorMessage = nil }
                    )
                }

                if policy.usingLocalFallback {
                    Text(
                        permText(
                            "mac.settings.permissions.fallback_notice",
                            "Showing local defaults. Changes will sync once the Nola Application Service is running."
                        )
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 14)
            .padding(.bottom, 6)

            Form {
                switch selectedTab {
                case .dataBoundary:
                    dataBoundarySections
                case .toolPermissions:
                    toolPermissionsSections
                case .savedRules:
                    savedRulesSections
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
        }
        .task {
            await loadPolicy()
        }
    }

    // MARK: - Tab 1: Data Boundary

    @ViewBuilder
    private var dataBoundarySections: some View {
        Section(permText("mac.settings.permissions.section.trust_tiers", "Model & External Agent Data Trust")) {
            Text(
                permText(
                    "mac.settings.permissions.trust_tiers.detail",
                    "Control what local context each model connection or external agent is allowed to receive."
                )
            )
            .font(.callout)
            .foregroundStyle(.secondary)

            ForEach(policy.connectionTrustTiers) { entry in
                Picker(
                    entry.name,
                    selection: Binding(
                        get: { entry.trustTier },
                        set: { newTier in
                            updateConnectionTrustTier(id: entry.id, tier: newTier)
                        }
                    )
                ) {
                    ForEach(MacDataTrustTier.allCases) { tier in
                        Text(tier.title).tag(tier)
                    }
                }
            }
        }

        Section(permText("mac.settings.permissions.section.privacy_memory", "Privacy & Memory Defaults")) {
            Picker(
                permText("mac.settings.permissions.pii_mode", "PII redaction"),
                selection: Binding(
                    get: { policy.piiRedactionMode },
                    set: { mode in
                        patchPolicy(["pii_redaction_mode": mode.rawValue]) {
                            $0.piiRedactionMode = mode
                        }
                    }
                )
            ) {
                ForEach(MacPiiRedactionMode.allCases) { mode in
                    Text(mode.title).tag(mode)
                }
            }

            Toggle(
                permText("mac.settings.permissions.memory_auto_recall", "Auto-recall long-term memory by default"),
                isOn: Binding(
                    get: { policy.memoryAutoRecall },
                    set: { enabled in
                        MacAssistantPreferences.setMemoryEnabled(enabled)
                        patchPolicy(["auto_recall_memory_default": enabled]) {
                            $0.memoryAutoRecall = enabled
                        }
                    }
                )
            )
            .toggleStyle(.macSwitch)

            Toggle(
                permText("mac.settings.permissions.retrieval_default", "Use indexed retrieval by default"),
                isOn: Binding(
                    get: { policy.retrievalEnabled },
                    set: { enabled in
                        MacAssistantPreferences.setRetrievalEnabled(enabled)
                        patchPolicy(["retrieval_default": ["mode": enabled ? "auto" : "off"]]) {
                            $0.retrievalEnabled = enabled
                        }
                    }
                )
            )
            .toggleStyle(.macSwitch)
        }

        Section(permText("mac.settings.permissions.section.data_sources", "Data Source Cloud Disclosure")) {
            if policy.dataSourceDisclosures.isEmpty {
                Text(
                    permText(
                        "mac.settings.permissions.data_sources.empty",
                        "No data sources configured yet. New data sources default to local-only."
                    )
                )
                .font(.callout)
                .foregroundStyle(.secondary)
            } else {
                ForEach(policy.dataSourceDisclosures) { source in
                    Toggle(
                        isOn: Binding(
                            get: { source.allowCloudContext },
                            set: { allowCloud in
                                updateDataSourceDisclosure(id: source.id, allowCloud: allowCloud)
                            }
                        )
                    ) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(source.name)
                            Text(
                                source.allowCloudContext
                                    ? permText("mac.settings.permissions.disclosure.allow_cloud", "Allow cloud context")
                                    : permText("mac.settings.permissions.disclosure.local_only", "Local only")
                            )
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        }
                    }
                    .toggleStyle(.macSwitch)
                }
            }
        }
    }

    // MARK: - Tab 2: Tool Permissions

    @ViewBuilder
    private var toolPermissionsSections: some View {
        Section(permText("mac.settings.permissions.section.default_profile", "Default Permission Profile")) {
            Picker(
                permText("mac.settings.permissions.default_profile", "Default permission mode"),
                selection: Binding(
                    get: { policy.defaultPermissionProfile },
                    set: { profile in
                        MacAssistantPreferences.setDefaultPermissionProfile(profile.rawValue)
                        patchPolicy(["default_permission_profile": profile.rawValue]) {
                            $0.defaultPermissionProfile = profile
                        }
                    }
                )
            ) {
                ForEach(MacUnifiedPermissionProfile.allCases) { profile in
                    Text(profile.title).tag(profile)
                }
            }
            .accessibilityIdentifier("settings.permissions.default_profile")

            Text(policy.defaultPermissionProfile.detail)
                .font(.caption)
                .foregroundStyle(.secondary)

            Toggle(
                permText("mac.settings.permissions.local_dev_tools", "Enable local developer tools"),
                isOn: Binding(
                    get: { policy.localDevToolsEnabled },
                    set: { enabled in
                        patchPolicy(["enable_local_dev_tools": enabled]) {
                            $0.localDevToolsEnabled = enabled
                        }
                    }
                )
            )
            .toggleStyle(.macSwitch)
        }

        Section(permText("mac.settings.permissions.section.domain_matrix", "Capability Domain Matrix")) {
            ForEach(MacToolCapabilityDomain.allCases) { domain in
                HStack(spacing: 10) {
                    Image(systemName: domain.symbol)
                        .foregroundStyle(.secondary)
                        .frame(width: 18)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(domain.title)
                            .font(.callout.weight(.medium))
                        Text(domain.detail)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Picker(
                        domain.title,
                        selection: Binding(
                            get: { policy.domainDecisions[domain] ?? .ask },
                            set: { decision in
                                var nextDecisions = policy.domainDecisions
                                nextDecisions[domain] = decision
                                let matrix = Dictionary(
                                    uniqueKeysWithValues: nextDecisions.map { ($0.key.rawValue, $0.value.rawValue) }
                                )
                                patchPolicy(["domain_policies": matrix]) {
                                    $0.domainDecisions[domain] = decision
                                }
                            }
                        )
                    ) {
                        ForEach(MacToolDomainDecision.allCases) { decision in
                            Text(decision.title).tag(decision)
                        }
                    }
                    .labelsHidden()
                    .frame(width: 110)
                }
                .padding(.vertical, 2)
            }
        }
    }

    // MARK: - Tab 3: Saved Rules

    @ViewBuilder
    private var savedRulesSections: some View {
        Section {
            if policy.savedRules.isEmpty {
                Text(
                    permText(
                        "mac.settings.permissions.saved_rules.empty",
                        "No saved \"Always Allow\" rules yet."
                    )
                )
                .font(.callout)
                .foregroundStyle(.secondary)
            } else {
                ForEach(policy.savedRules) { rule in
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(rule.toolPattern)
                                    .font(.callout.monospaced().weight(.medium))
                                Text(rule.action.uppercased())
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1)
                                    .background(Color.accentColor.opacity(0.14), in: Capsule())
                            }
                            if let resource = rule.resourcePattern, !resource.isEmpty {
                                Text(resource)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                        }
                        Spacer()
                        Button(permText("mac.settings.permissions.revoke", "Revoke"), role: .destructive) {
                            revokeRule(id: rule.id)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
            }
        } header: {
            HStack {
                Text(permText("mac.settings.permissions.section.saved_rules", "Saved Always-Allow Rules"))
                Spacer()
                if !policy.savedRules.isEmpty {
                    Button(permText("mac.settings.permissions.clear_all", "Clear All"), role: .destructive) {
                        clearAllRules()
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.small)
                }
            }
        }

        Section(permText("mac.settings.permissions.section.bash_prefixes", "Allowed Command Prefixes")) {
            Text(
                permText(
                    "mac.settings.permissions.bash_prefixes.detail",
                    "Shell command prefixes approved for automatic execution inside the workspace."
                )
            )
            .font(.caption)
            .foregroundStyle(.secondary)

            HStack(spacing: 8) {
                TextField(
                    permText("mac.settings.permissions.bash_prefixes.placeholder", "e.g. git status, cargo test"),
                    text: $newBashPrefix
                )
                .textFieldStyle(.roundedBorder)
                .onSubmit { addBashPrefix() }

                Button(permText("mac.settings.permissions.add", "Add")) {
                    addBashPrefix()
                }
                .buttonStyle(.bordered)
                .disabled(newBashPrefix.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }

            if policy.bashPrefixes.isEmpty {
                Text(permText("mac.settings.permissions.bash_prefixes.empty", "No custom command prefixes configured."))
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(policy.bashPrefixes, id: \.self) { prefix in
                    HStack {
                        Text(prefix)
                            .font(.callout.monospaced())
                        Spacer()
                        Button(permText("mac.settings.permissions.remove", "Remove"), role: .destructive) {
                            removeBashPrefix(prefix)
                        }
                        .buttonStyle(.borderless)
                        .controlSize(.small)
                    }
                }
            }
        }
    }

    // MARK: - Rust Core IPC

    private func loadPolicy() async {
        isLoading = true
        defer { isLoading = false }
        let result = await Task.detached(priority: .userInitiated) {
            Self.executeCommand(["type": "security_policy_get"])
        }.value
        switch result {
        case .success(let data):
            if let decoded = MacSecurityPolicyState.decode(from: data) {
                policy = decoded
                errorMessage = nil
            }
        case .failure:
            // Optimistic local fallback when host is not yet started or command is unavailable.
            policy = MacSecurityPolicyState.localFallback()
        }
    }

    private func syncLocalPreferences(from state: MacSecurityPolicyState) {
        MacAssistantPreferences.setDefaultPermissionProfile(state.defaultPermissionProfile.rawValue)
        MacAssistantPreferences.setMemoryEnabled(state.memoryAutoRecall)
        MacAssistantPreferences.setRetrievalEnabled(state.retrievalEnabled)
    }

    private func enqueueMutation(rollbackPolicy: MacSecurityPolicyState, commandData: Data) {
        let previousTask = pendingMutationTask
        pendingMutationTask = Task { @MainActor in
            await previousTask?.value
            let result = await Task.detached(priority: .userInitiated) {
                Self.executeRaw(commandData)
            }.value
            switch result {
            case .success(let data):
                if let decoded = MacSecurityPolicyState.decode(from: data) {
                    policy = decoded
                    syncLocalPreferences(from: decoded)
                }
                errorMessage = nil
            case .failure(let error):
                errorMessage = error.localizedDescription
                let reloadResult = await Task.detached(priority: .userInitiated) {
                    Self.executeCommand(["type": "security_policy_get"])
                }.value
                if case .success(let data) = reloadResult,
                   let decoded = MacSecurityPolicyState.decode(from: data) {
                    policy = decoded
                    syncLocalPreferences(from: decoded)
                } else {
                    policy = rollbackPolicy
                    syncLocalPreferences(from: rollbackPolicy)
                }
            }
        }
    }

    private func patchPolicy(
        _ patch: [String: Any],
        optimistic: (inout MacSecurityPolicyState) -> Void
    ) {
        let previous = policy
        optimistic(&policy)
        var payload: [String: Any] = ["type": "security_policy_patch"]
        payload["patch"] = patch
        for (key, value) in patch {
            payload[key] = value
        }
        guard let commandData = try? JSONSerialization.data(withJSONObject: payload) else {
            policy = previous
            syncLocalPreferences(from: previous)
            return
        }
        enqueueMutation(rollbackPolicy: previous, commandData: commandData)
    }

    private func updateConnectionTrustTier(id: String, tier: MacDataTrustTier) {
        var nextTiers = policy.connectionTrustTiers
        if let idx = nextTiers.firstIndex(where: { $0.id == id }) {
            nextTiers[idx].trustTier = tier
        }
        let tiers = Dictionary(
            uniqueKeysWithValues: nextTiers.map { ($0.id, $0.trustTier.rawValue) }
        )
        patchPolicy(["connection_trust_tiers": tiers]) {
            if let idx = $0.connectionTrustTiers.firstIndex(where: { $0.id == id }) {
                $0.connectionTrustTiers[idx].trustTier = tier
            }
        }
    }

    private func updateDataSourceDisclosure(id: String, allowCloud: Bool) {
        patchPolicy(["data_source_privacy": [id: allowCloud ? "allow-cloud-context" : "local-only"]]) {
            if let idx = $0.dataSourceDisclosures.firstIndex(where: { $0.id == id }) {
                $0.dataSourceDisclosures[idx].allowCloudContext = allowCloud
            }
        }
    }

    private func revokeRule(id: String) {
        let previous = policy
        policy.savedRules.removeAll { $0.id == id }
        let payload: [String: Any] = [
            "type": "security_policy_revoke_rule",
            "rule_id": id,
        ]
        guard let commandData = try? JSONSerialization.data(withJSONObject: payload) else {
            policy = previous
            return
        }
        enqueueMutation(rollbackPolicy: previous, commandData: commandData)
    }

    private func clearAllRules() {
        let previous = policy
        policy.savedRules.removeAll()
        let payload: [String: Any] = [
            "type": "security_policy_revoke_rule",
            "clear_all": true,
        ]
        guard let commandData = try? JSONSerialization.data(withJSONObject: payload) else {
            policy = previous
            return
        }
        enqueueMutation(rollbackPolicy: previous, commandData: commandData)
    }

    private func addBashPrefix() {
        let trimmed = newBashPrefix.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !policy.bashPrefixes.contains(trimmed) else {
            newBashPrefix = ""
            return
        }
        let nextPrefixes = policy.bashPrefixes + [trimmed]
        newBashPrefix = ""
        patchPolicy(["bash_prefixes": nextPrefixes]) {
            $0.bashPrefixes = nextPrefixes
        }
    }

    private func removeBashPrefix(_ prefix: String) {
        let nextPrefixes = policy.bashPrefixes.filter { $0 != prefix }
        patchPolicy(["bash_prefixes": nextPrefixes]) {
            $0.bashPrefixes = nextPrefixes
        }
    }

    nonisolated private static func executeCommand(_ payload: [String: Any]) -> Result<Data, Error> {
        do {
            let data = try JSONSerialization.data(withJSONObject: payload)
            return executeRaw(data)
        } catch {
            return .failure(error)
        }
    }

    nonisolated private static func executeRaw(_ data: Data) -> Result<Data, Error> {
        do {
            return .success(try MacApplicationPort.shared.executeRawCommand(data))
        } catch {
            return .failure(error)
        }
    }
}

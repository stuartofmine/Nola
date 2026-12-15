// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Unified iOS Settings screen for Permissions & Data Access Control
//   (Data Boundary, Tool Permissions, and Saved Rules) backed by Rust Core
//   `security_policy_get` / `security_policy_patch` / `security_policy_revoke_rule`.

import SwiftUI

nonisolated private func iosPermText(_ key: String, _ fallback: String) -> String {
    let localized = Bundle.main.localizedString(forKey: key, value: fallback, table: nil)
    return localized == key ? fallback : localized
}

// MARK: - Canonical Wire Models

nonisolated enum IOSDataTrustTier: String, CaseIterable, Identifiable, Codable, Sendable {
    case localTrusted = "local_trusted"
    case controlledCloud = "controlled_cloud"
    case strictIsolated = "strict_isolated"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .localTrusted:
            return iosPermText("settings.permissions.tier.local_trusted", "Local Trusted")
        case .controlledCloud:
            return iosPermText("settings.permissions.tier.controlled_cloud", "Controlled Cloud")
        case .strictIsolated:
            return iosPermText("settings.permissions.tier.strict_isolated", "Strict Isolated")
        }
    }

    var detail: String {
        switch self {
        case .localTrusted:
            return iosPermText(
                "settings.permissions.tier.local_trusted.detail",
                "Workspace files, all memories, and local data sources. Credentials redacted."
            )
        case .controlledCloud:
            return iosPermText(
                "settings.permissions.tier.controlled_cloud.detail",
                "Workspace files, non-sensitive memories, and cloud-approved sources with PII redaction."
            )
        case .strictIsolated:
            return iosPermText(
                "settings.permissions.tier.strict_isolated.detail",
                "Current conversation text only. Blocks memory, data sources, and file uploads."
            )
        }
    }
}

nonisolated enum IOSPiiRedactionMode: String, CaseIterable, Identifiable, Codable, Sendable {
    case auto
    case always
    case never

    var id: String { rawValue }

    var title: String {
        switch self {
        case .auto:
            return iosPermText("settings.permissions.pii.auto", "Automatic (Cloud Only)")
        case .always:
            return iosPermText("settings.permissions.pii.always", "Always Redact")
        case .never:
            return iosPermText("settings.permissions.pii.never", "Never")
        }
    }
}

nonisolated enum IOSUnifiedPermissionProfile: String, CaseIterable, Identifiable, Codable, Sendable {
    case cautious = "cautious"
    case workspaceAuto = "workspace_auto"
    case allowAll = "allow_all"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .cautious:
            return iosPermText("settings.permissions.profile.cautious", "Cautious")
        case .workspaceAuto:
            return iosPermText("settings.permissions.profile.workspace_auto", "Workspace Auto")
        case .allowAll:
            return iosPermText("settings.permissions.profile.allow_all", "Allow All")
        }
    }

    var detail: String {
        switch self {
        case .cautious:
            return iosPermText(
                "settings.permissions.profile.cautious.detail",
                "Ask before file edits, shell commands, or network actions."
            )
        case .workspaceAuto:
            return iosPermText(
                "settings.permissions.profile.workspace_auto.detail",
                "Allow in-workspace edits and sandboxed commands; ask on sensitive paths or external actions."
            )
        case .allowAll:
            return iosPermText(
                "settings.permissions.profile.allow_all.detail",
                "Allow tool operations without prompting unless explicitly denied by a domain policy."
            )
        }
    }
}

nonisolated enum IOSToolDomainDecision: String, CaseIterable, Identifiable, Codable, Sendable {
    case allow
    case ask
    case deny

    var id: String { rawValue }

    var title: String {
        switch self {
        case .allow:
            return iosPermText("settings.permissions.decision.allow", "Allow")
        case .ask:
            return iosPermText("settings.permissions.decision.ask", "Ask")
        case .deny:
            return iosPermText("settings.permissions.decision.deny", "Deny")
        }
    }
}

nonisolated enum IOSToolCapabilityDomain: String, CaseIterable, Identifiable, Sendable {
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
            return iosPermText("settings.permissions.domain.files", "Files")
        case .shell:
            return iosPermText("settings.permissions.domain.shell", "Shell & Terminal")
        case .network:
            return iosPermText("settings.permissions.domain.network", "Network & Web")
        case .mcp:
            return iosPermText("settings.permissions.domain.mcp", "MCP & External Services")
        case .browserDesktop:
            return iosPermText("settings.permissions.domain.browser_desktop", "Browser & Desktop")
        case .externalAgents:
            return iosPermText("settings.permissions.domain.external_agents", "External Agents")
        }
    }

    var detail: String {
        switch self {
        case .files:
            return iosPermText("settings.permissions.domain.files.detail", "Read, create, and modify workspace files.")
        case .shell:
            return iosPermText("settings.permissions.domain.shell.detail", "Execute terminal commands and local developer scripts.")
        case .network:
            return iosPermText("settings.permissions.domain.network.detail", "Web search, page fetches, and remote HTTP requests.")
        case .mcp:
            return iosPermText("settings.permissions.domain.mcp.detail", "Invoke tools exposed by connected MCP servers.")
        case .browserDesktop:
            return iosPermText("settings.permissions.domain.browser_desktop.detail", "Automate browser tabs and desktop controls.")
        case .externalAgents:
            return iosPermText("settings.permissions.domain.external_agents.detail", "Delegate turns to Codex, Claude Code, Antigravity, or OpenCode.")
        }
    }
}

nonisolated struct IOSSecurityConnectionTrustEntry: Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let kind: String
    var trustTier: IOSDataTrustTier
}

nonisolated struct IOSSecurityDataSourceDisclosure: Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    var allowCloudContext: Bool
}

nonisolated struct IOSSavedPermissionRule: Identifiable, Equatable, Sendable {
    let id: String
    let scope: String
    let action: String
    let toolPattern: String
    let resourcePattern: String?
}

nonisolated struct IOSSecurityPolicyState: Equatable, Sendable {
    var defaultPermissionProfile: IOSUnifiedPermissionProfile = .workspaceAuto
    var piiRedactionMode: IOSPiiRedactionMode = .auto
    var memoryAutoRecall: Bool = true
    var retrievalEnabled: Bool = true
    var localDevToolsEnabled: Bool = true
    var domainDecisions: [IOSToolCapabilityDomain: IOSToolDomainDecision] = [
        .files: .ask,
        .shell: .ask,
        .network: .allow,
        .mcp: .ask,
        .browserDesktop: .ask,
        .externalAgents: .allow,
    ]
    var connectionTrustTiers: [IOSSecurityConnectionTrustEntry] = [
        .init(id: "external:codex", name: "Codex", kind: "external_agent", trustTier: .controlledCloud),
        .init(id: "external:claude_code", name: "Claude Code", kind: "external_agent", trustTier: .controlledCloud),
        .init(id: "external:antigravity", name: "Antigravity", kind: "external_agent", trustTier: .controlledCloud),
        .init(id: "external:opencode", name: "OpenCode", kind: "external_agent", trustTier: .controlledCloud),
    ]
    var dataSourceDisclosures: [IOSSecurityDataSourceDisclosure] = []
    var savedRules: [IOSSavedPermissionRule] = []
    var bashPrefixes: [String] = []
    var usingLocalFallback: Bool = false

    static func localFallback() -> IOSSecurityPolicyState {
        var state = IOSSecurityPolicyState()
        state.usingLocalFallback = true
        return state
    }

    static func decode(from data: Data) -> IOSSecurityPolicyState? {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        var state = IOSSecurityPolicyState()

        let dataBoundary = root["data_boundary"] as? [String: Any]
        let toolPolicy = root["tool_policy"] as? [String: Any]
        let savedRulesObj = root["saved_rules"] as? [String: Any]

        // Tool policy
        if let rawProfile = toolPolicy?["default_permission_profile"] as? String
            ?? root["default_permission_profile"] as? String
            ?? root["permission_profile"] as? String,
           let parsed = IOSUnifiedPermissionProfile(rawValue: rawProfile) {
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
            for domain in IOSToolCapabilityDomain.allCases {
                if let raw = matrix[domain.rawValue], let decision = IOSToolDomainDecision(rawValue: raw) {
                    state.domainDecisions[domain] = decision
                }
            }
        }

        // Data boundary
        if let rawPii = dataBoundary?["pii_redaction_mode"] as? String
            ?? root["pii_redaction_mode"] as? String,
           let parsed = IOSPiiRedactionMode(rawValue: rawPii) {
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
            let entries: [IOSSecurityConnectionTrustEntry] = trustList.compactMap { item in
                guard let id = item["id"] as? String else { return nil }
                let name = (item["display_name"] as? String)
                    ?? (item["name"] as? String)
                    ?? Self.displayNameForTrustKey(id)
                let kind = (item["kind"] as? String)
                    ?? (id.hasPrefix("external:") ? "external_agent" : "connection")
                let tier = (item["trust_tier"] as? String)
                    .flatMap(IOSDataTrustTier.init(rawValue:)) ?? .controlledCloud
                return .init(id: id, name: name, kind: kind, trustTier: tier)
            }
            if !entries.isEmpty {
                state.connectionTrustTiers = entries
            }
        } else if let trustMap = dataBoundary?["connection_trust_tiers"] as? [String: String]
            ?? root["connection_trust_tiers"] as? [String: String], !trustMap.isEmpty {
            state.connectionTrustTiers = trustMap.sorted(by: { $0.key < $1.key }).map { key, rawTier in
                let tier = IOSDataTrustTier(rawValue: rawTier) ?? .controlledCloud
                let displayName = Self.displayNameForTrustKey(key)
                let kind = key.hasPrefix("external:") ? "external_agent" : "connection"
                return .init(id: key, name: displayName, kind: kind, trustTier: tier)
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
                return IOSSavedPermissionRule(
                    id: id,
                    scope: scope,
                    action: action,
                    toolPattern: tool,
                    resourcePattern: resource
                )
            }
        }
        guard let prefixes = savedRulesObj?["bash_prefixes"] as? [String]
            ?? root["bash_prefixes"] as? [String] else { return nil }
        state.bashPrefixes = prefixes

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

private enum IOSPermissionsTab: String, CaseIterable, Identifiable {
    case dataBoundary
    case toolPermissions
    case savedRules

    var id: String { rawValue }

    var title: String {
        switch self {
        case .dataBoundary:
            return iosPermText("settings.permissions.tab.data_boundary", "Data Boundary")
        case .toolPermissions:
            return iosPermText("settings.permissions.tab.tool_permissions", "Tool Permissions")
        case .savedRules:
            return iosPermText("settings.permissions.tab.saved_rules", "Saved Rules")
        }
    }
}

struct IOSPermissionsAndDataView: View {
    @EnvironmentObject var container: ServiceContainer
    @State private var selectedTab: IOSPermissionsTab = .dataBoundary
    @State private var policy = IOSSecurityPolicyState.localFallback()
    @State private var isLoading = false
    private var isUpdatingPolicy: Bool { pendingMutationTask != nil }
    private var policyLocked: Bool { policy.usingLocalFallback || isLoading || isUpdatingPolicy }
    @State private var errorMessage: String?
    @State private var newBashPrefix = ""
    @State private var showingClearDataAlert = false
    @State private var showingExportSheet = false
    @State private var exportedFileURL: URL?
    @State private var exportPartial = false
    @State private var exportCompleted = false
    @State private var exportCompletionError: String?
    @State private var isExporting = false
    @State private var isClearingData = false
    @State private var localDataSize = "—"
    @State private var operationMessage: String?
    @State private var operationIsError = false
    @State private var pendingMutationTask: Task<Void, Never>?

    var body: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                Picker("", selection: $selectedTab) {
                    ForEach(IOSPermissionsTab.allCases) { tab in
                        Text(tab.title).tag(tab)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .accessibilityIdentifier("settings.permissions.tab_picker")

                if let errorMessage, !errorMessage.isEmpty {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(DesignTokens.dangerColor)
                        Text(errorMessage)
                            .font(.caption)
                            .foregroundStyle(DesignTokens.contentColor)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Button {
                            self.errorMessage = nil
                        } label: {
                            Image(systemName: "xmark")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .fill(DesignTokens.dangerColor.opacity(0.1))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(DesignTokens.dangerColor.opacity(0.28), lineWidth: 0.75)
                    )
                }

                if let operationMessage, !operationMessage.isEmpty {
                    let bannerTint = operationIsError ? DesignTokens.dangerColor : DesignTokens.successColor
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: operationIsError ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(bannerTint)
                        Text(operationMessage)
                            .font(.caption)
                            .foregroundStyle(DesignTokens.contentColor)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Button {
                            withAnimation(DesignTokens.responsiveAnimation) {
                                self.operationMessage = nil
                            }
                        } label: {
                            Image(systemName: "xmark")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close action"))
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .fill(bannerTint.opacity(0.1))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(bannerTint.opacity(0.28), lineWidth: 0.75)
                    )
                }

                if policy.usingLocalFallback {
                    Text(
                        iosPermText(
                            "settings.permissions.fallback_notice",
                            "Showing local defaults. Reload permissions before editing."
                        )
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 10)
            .padding(.bottom, 6)

            Form {
                switch selectedTab {
                case .dataBoundary:
                    dataBoundarySections.disabled(policyLocked)
                    localDataSection
                case .toolPermissions:
                    toolPermissionsSections.disabled(policyLocked)
                case .savedRules:
                    savedRulesSections.disabled(policyLocked)
                }
            }
            .scrollContentBackground(.hidden)
            .background(NolaPageBackground())
        }
        .background(NolaPageBackground())
        .navigationTitle(iosPermText("settings.navigation.permissionsAndData", "Permissions & Data"))
        .navigationBarTitleDisplayMode(.inline)
        .task {
            refreshLocalDataSize()
            await loadPolicy()
        }
        .refreshable {
            refreshLocalDataSize()
            await loadPolicy()
        }
        .alert(L10n.settingsClearAllData, isPresented: $showingClearDataAlert) {
            Button(L10n.cancel, role: .cancel) {}
            Button(L10n.settingsClearAllData, role: .destructive) { beginClearAllData() }
        } message: {
            Text(L10n.settingsClearAllDataWarning)
        }
        .sheet(isPresented: $showingExportSheet, onDismiss: finishExportPresentation) {
            if let exportedFileURL {
                ShareSheet(items: [exportedFileURL]) { completed, error in
                    exportCompleted = completed
                    exportCompletionError = error?.localizedDescription
                }
            }
        }
    }

    // MARK: - Tab 1: Data Boundary

    @ViewBuilder
    private var dataBoundarySections: some View {
        Section {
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
                    ForEach(IOSDataTrustTier.allCases) { tier in
                        Text(tier.title).tag(tier)
                    }
                }
            }
        } header: {
            Text(iosPermText("settings.permissions.section.trust_tiers", "Model & External Agent Data Trust"))
        } footer: {
            Text(
                iosPermText(
                    "settings.permissions.trust_tiers.detail",
                    "Control what local context each model connection or external agent is allowed to receive."
                )
            )
        }

        Section(iosPermText("settings.permissions.section.privacy_memory", "Privacy & Memory Defaults")) {
            Picker(
                iosPermText("settings.permissions.pii_mode", "PII redaction"),
                selection: Binding(
                    get: { policy.piiRedactionMode },
                    set: { mode in
                        policy.piiRedactionMode = mode
                        patchPolicy(["pii_redaction_mode": mode.rawValue])
                    }
                )
            ) {
                ForEach(IOSPiiRedactionMode.allCases) { mode in
                    Text(mode.title).tag(mode)
                }
            }

            Toggle(
                iosPermText("settings.permissions.memory_auto_recall", "Auto-recall long-term memory by default"),
                isOn: Binding(
                    get: { policy.memoryAutoRecall },
                    set: { enabled in
                        policy.memoryAutoRecall = enabled
                        patchPolicy(["auto_recall_memory_default": enabled])
                    }
                )
            )

            Toggle(
                iosPermText("settings.permissions.retrieval_default", "Use indexed retrieval by default"),
                isOn: Binding(
                    get: { policy.retrievalEnabled },
                    set: { enabled in
                        policy.retrievalEnabled = enabled
                        patchPolicy(["retrieval_default": ["mode": enabled ? "auto" : "off"]])
                    }
                )
            )
        }

        Section(iosPermText("settings.permissions.section.data_sources", "Data Source Cloud Disclosure")) {
            if policy.dataSourceDisclosures.isEmpty {
                Text(
                    iosPermText(
                        "settings.permissions.data_sources.empty",
                        "No data sources configured yet. New data sources default to local-only."
                    )
                )
                .font(.footnote)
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
                                    ? iosPermText("settings.permissions.disclosure.allow_cloud", "Allow cloud context")
                                    : iosPermText("settings.permissions.disclosure.local_only", "Local only")
                            )
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }

    }

    private var localDataSection: some View {
        Section(L10n.settingsSectionDataManagement) {
            HStack {
                Label(L10n.settingsLocalDataSize, systemImage: "internaldrive")
                Spacer()
                Text(localDataSize)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }

            Button {
                beginExport()
            } label: {
                HStack(spacing: 10) {
                    if isExporting {
                        ProgressView()
                            .controlSize(.small)
                    } else {
                        Image(systemName: "square.and.arrow.up")
                            .foregroundStyle(DesignTokens.actionColor)
                    }
                    Text(
                        isExporting
                            ? NSLocalizedString("settings.data.exporting", value: "Preparing export…", comment: "Export in progress")
                            : L10n.settingsExportData
                    )
                    .foregroundStyle(DesignTokens.contentColor)
                }
            }
            .disabled(isExporting || isClearingData)

            NavigationLink {
                PrivacyDisclosureView()
            } label: {
                Label(
                    NSLocalizedString("privacy.disclosure.nav.title", value: "Privacy", comment: "Privacy disclosure title"),
                    systemImage: "hand.raised.fill"
                )
            }

            Button(role: .destructive) {
                showingClearDataAlert = true
            } label: {
                HStack(spacing: 10) {
                    if isClearingData {
                        ProgressView()
                            .controlSize(.small)
                    } else {
                        Image(systemName: "trash")
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        Text(
                            isClearingData
                                ? NSLocalizedString("settings.data.clearing", value: "Clearing data…", comment: "Clear data in progress")
                                : L10n.settingsClearAllData
                        )
                        Text(
                            NSLocalizedString(
                                "settings.data.clear.detail",
                                value: "Remove conversations, memories, and connected data",
                                comment: "Clear data detail"
                            )
                        )
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    }
                }
            }
            .disabled(isExporting || isClearingData)
            .accessibilityIdentifier("settings.privacy.clear")
        }
    }

    // MARK: - Tab 2: Tool Permissions

    @ViewBuilder
    private var toolPermissionsSections: some View {
        Section {
            Picker(
                iosPermText("settings.permissions.default_profile", "Default permission mode"),
                selection: Binding(
                    get: { policy.defaultPermissionProfile },
                    set: { profile in
                        policy.defaultPermissionProfile = profile
                        patchPolicy(["default_permission_profile": profile.rawValue])
                    }
                )
            ) {
                ForEach(IOSUnifiedPermissionProfile.allCases) { profile in
                    Text(profile.title).tag(profile)
                }
            }
            .accessibilityIdentifier("settings.permissions.default_profile")

            Toggle(
                iosPermText("settings.permissions.local_dev_tools", "Enable local developer tools"),
                isOn: Binding(
                    get: { policy.localDevToolsEnabled },
                    set: { enabled in
                        policy.localDevToolsEnabled = enabled
                        patchPolicy(["enable_local_dev_tools": enabled])
                    }
                )
            )
        } header: {
            Text(iosPermText("settings.permissions.section.default_profile", "Default Permission Profile"))
        } footer: {
            Text(policy.defaultPermissionProfile.detail)
        }

        Section(iosPermText("settings.permissions.section.domain_matrix", "Capability Domain Matrix")) {
            ForEach(IOSToolCapabilityDomain.allCases) { domain in
                HStack(alignment: .center, spacing: 10) {
                    Image(systemName: domain.symbol)
                        .foregroundStyle(.secondary)
                        .frame(width: 20)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(domain.title)
                            .font(.subheadline.weight(.medium))
                        Text(domain.detail)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 8)
                    Picker(
                        domain.title,
                        selection: Binding(
                            get: { policy.domainDecisions[domain] ?? .ask },
                            set: { decision in
                                policy.domainDecisions[domain] = decision
                                let matrix = Dictionary(
                                    uniqueKeysWithValues: policy.domainDecisions.map { ($0.key.rawValue, $0.value.rawValue) }
                                )
                                patchPolicy(["domain_policies": matrix])
                            }
                        )
                    ) {
                        ForEach(IOSToolDomainDecision.allCases) { decision in
                            Text(decision.title).tag(decision)
                        }
                    }
                    .labelsHidden()
                    .pickerStyle(.menu)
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
                    iosPermText(
                        "settings.permissions.saved_rules.empty",
                        "No saved \"Always Allow\" rules yet."
                    )
                )
                .font(.footnote)
                .foregroundStyle(.secondary)
            } else {
                ForEach(policy.savedRules) { rule in
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(rule.toolPattern)
                                    .font(.subheadline.monospaced().weight(.medium))
                                Text(rule.action.uppercased())
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1.5)
                                    .background(DesignTokens.actionColor.opacity(0.14), in: Capsule())
                            }
                            if let resource = rule.resourcePattern, !resource.isEmpty {
                                Text(resource)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                        }
                        Spacer(minLength: 8)
                        Button(iosPermText("settings.permissions.revoke", "Revoke"), role: .destructive) {
                            revokeRule(id: rule.id)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
            }
        } header: {
            HStack {
                Text(iosPermText("settings.permissions.section.saved_rules", "Saved Always-Allow Rules"))
                Spacer()
                if !policy.savedRules.isEmpty {
                    Button(iosPermText("settings.permissions.clear_all", "Clear All"), role: .destructive) {
                        clearAllRules()
                    }
                    .font(.caption.weight(.semibold))
                }
            }
        }

        Section {
            HStack(spacing: 8) {
                TextField(
                    iosPermText("settings.permissions.bash_prefixes.placeholder", "e.g. git status, cargo test"),
                    text: $newBashPrefix
                )
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .onSubmit { addBashPrefix() }

                Button(iosPermText("settings.permissions.add", "Add")) {
                    addBashPrefix()
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(newBashPrefix.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }

            if policy.bashPrefixes.isEmpty {
                Text(iosPermText("settings.permissions.bash_prefixes.empty", "No custom command prefixes configured."))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(policy.bashPrefixes, id: \.self) { prefix in
                    HStack {
                        Text(prefix)
                            .font(.subheadline.monospaced())
                        Spacer()
                        Button(iosPermText("settings.permissions.remove", "Remove"), role: .destructive) {
                            removeBashPrefix(prefix)
                        }
                        .font(.footnote)
                    }
                }
            }
        } header: {
            Text(iosPermText("settings.permissions.section.bash_prefixes", "Allowed Command Prefixes"))
        } footer: {
            Text(
                iosPermText(
                    "settings.permissions.bash_prefixes.detail",
                    "Shell command prefixes approved for automatic execution inside the workspace."
                )
            )
        }
    }

    // MARK: - Rust Core Commands

    private func loadPolicy(preservingError: Bool = false) async {
        guard !isLoading, !isUpdatingPolicy || preservingError else { return }
        isLoading = true
        defer { isLoading = false }
        let runtime = container.applicationRuntime
        let result = await Task.detached(priority: .userInitiated) {
            Self.executeCommand(["type": "security_policy_get"], runtime: runtime)
        }.value
        switch result {
        case .success(let data):
            if let decoded = IOSSecurityPolicyState.decode(from: data) {
                policy = decoded
                if !preservingError {
                    errorMessage = nil
                }
            } else {
                policy = IOSSecurityPolicyState.localFallback()
                errorMessage = IOSApplicationRuntimeError.invalidResponse.localizedDescription
            }
        case .failure(let error):
            policy = IOSSecurityPolicyState.localFallback()
            errorMessage = error.localizedDescription
        }
    }

    private func enqueueSerializedMutation(_ commandData: Data) {
        guard !policyLocked else { return }
        let runtime = container.applicationRuntime
        pendingMutationTask = Task { @MainActor in
            defer { pendingMutationTask = nil }
            let result = await Task.detached(priority: .userInitiated) {
                Self.executeRaw(commandData, runtime: runtime)
            }.value
            switch result {
            case .success(let data):
                guard let decoded = IOSSecurityPolicyState.decode(from: data) else {
                    policy = IOSSecurityPolicyState.localFallback()
                    errorMessage = IOSApplicationRuntimeError.invalidResponse.localizedDescription
                    return
                }
                policy = decoded
                errorMessage = nil
            case .failure(let error):
                errorMessage = error.localizedDescription
                await loadPolicy(preservingError: true)
            }
        }
    }

    private func patchPolicy(_ patch: [String: Any]) {
        var payload: [String: Any] = ["type": "security_policy_patch"]
        for (key, value) in patch {
            payload[key] = value
        }
        guard let commandData = try? JSONSerialization.data(withJSONObject: payload) else { return }
        enqueueSerializedMutation(commandData)
    }

    private func updateConnectionTrustTier(id: String, tier: IOSDataTrustTier) {
        if let idx = policy.connectionTrustTiers.firstIndex(where: { $0.id == id }) {
            policy.connectionTrustTiers[idx].trustTier = tier
        }
        let tiers = Dictionary(
            policy.connectionTrustTiers.map { ($0.id, $0.trustTier.rawValue) },
            uniquingKeysWith: { _, latest in latest }
        )
        patchPolicy(["connection_trust_tiers": tiers])
    }

    private func updateDataSourceDisclosure(id: String, allowCloud: Bool) {
        if let idx = policy.dataSourceDisclosures.firstIndex(where: { $0.id == id }) {
            policy.dataSourceDisclosures[idx].allowCloudContext = allowCloud
        }
        let disclosures = Dictionary(
            policy.dataSourceDisclosures.map {
                ($0.id, $0.allowCloudContext ? "allow-cloud-context" : "local-only")
            },
            uniquingKeysWith: { _, latest in latest }
        )
        patchPolicy(["data_source_privacy": disclosures])
    }

    private func revokeRule(id: String) {
        policy.savedRules.removeAll { $0.id == id }
        let payload: [String: Any] = [
            "type": "security_policy_revoke_rule",
            "rule_id": id,
        ]
        guard let commandData = try? JSONSerialization.data(withJSONObject: payload) else { return }
        enqueueSerializedMutation(commandData)
    }

    private func clearAllRules() {
        policy.savedRules.removeAll()
        let payload: [String: Any] = [
            "type": "security_policy_revoke_rule",
        ]
        guard let commandData = try? JSONSerialization.data(withJSONObject: payload) else { return }
        enqueueSerializedMutation(commandData)
    }

    private func addBashPrefix() {
        guard !policyLocked else { return }
        let trimmed = newBashPrefix.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !policy.bashPrefixes.contains(trimmed) else {
            newBashPrefix = ""
            return
        }
        policy.bashPrefixes.append(trimmed)
        newBashPrefix = ""
        patchPolicy(["bash_prefixes": policy.bashPrefixes])
    }

    private func removeBashPrefix(_ prefix: String) {
        guard !policyLocked else { return }
        policy.bashPrefixes.removeAll { $0 == prefix }
        patchPolicy(["bash_prefixes": policy.bashPrefixes])
    }

    // MARK: - Local Data Management

    private func refreshLocalDataSize() {
        let databaseURL = container.applicationRuntime.databaseURL
        Task.detached(priority: .utility) {
            let size = DataManager.computeDataSize(databaseURL: databaseURL)
            await MainActor.run {
                localDataSize = size
            }
        }
    }

    private func beginExport() {
        guard !isExporting, !isClearingData else { return }
        operationMessage = nil
        operationIsError = false
        isExporting = true
        Task { @MainActor in
            defer { isExporting = false }
            await Task.yield()
            do {
                guard let result = await container.dataManager.prepareExport() else {
                    throw CocoaError(.fileWriteUnknown)
                }
                exportPartial = result.partial
                let data = result.data
                let url: URL = try await Task.detached(priority: .userInitiated) {
                    let directory = FileManager.default.temporaryDirectory
                    let formatter = DateFormatter()
                    formatter.locale = Locale(identifier: "en_US_POSIX")
                    formatter.dateFormat = "yyyy-MM-dd-HHmmss"
                    let targetURL = directory.appendingPathComponent("Nola-Export-\(formatter.string(from: Date())).json")
                    try data.write(to: targetURL, options: .atomic)
                    return targetURL
                }.value
                exportedFileURL = url
                exportCompleted = false
                exportCompletionError = nil
                showingExportSheet = true
                refreshLocalDataSize()
            } catch {
                operationIsError = true
                operationMessage = String(
                    format: NSLocalizedString("settings.data.export_failed", value: "Could not create the export: %@", comment: "Export failed"),
                    error.localizedDescription
                )
            }
        }
    }

    private func beginClearAllData() {
        guard !isClearingData, !isExporting else { return }
        operationMessage = nil
        operationIsError = false
        isClearingData = true
        Task { @MainActor in
            defer { isClearingData = false }
            await Task.yield()
            let completelyCleared = await SettingsView.clearLocalData(container: container)
            refreshLocalDataSize()
            operationIsError = !completelyCleared
            operationMessage = completelyCleared
                ? NSLocalizedString("settings.data.clear_complete", value: "Local data was cleared.", comment: "Clear data completed")
                : NSLocalizedString("settings.data.clear_partial", value: "Some local data could not be removed. Review the remaining conversations and data sources.", comment: "Clear data partially completed")
        }
    }

    private func finishExportPresentation() {
        if let exportedFileURL {
            try? FileManager.default.removeItem(at: exportedFileURL)
            self.exportedFileURL = nil
        }
        if let exportCompletionError {
            operationIsError = true
            operationMessage = String(
                format: NSLocalizedString("settings.data.export_failed", value: "Could not create the export: %@", comment: "Export failed"),
                exportCompletionError
            )
        } else if exportPartial {
            operationIsError = true
            operationMessage = NSLocalizedString("settings.data.export_partial", comment: "Incomplete export")
        } else if exportCompleted {
            operationIsError = false
            operationMessage = NSLocalizedString(
                "settings.data.export_complete",
                value: "Export prepared successfully.",
                comment: "Export completed"
            )
        } else {
            operationIsError = false
            operationMessage = nil
        }
        exportCompleted = false
        exportCompletionError = nil
    }

    nonisolated private static func executeCommand(_ payload: [String: Any], runtime: IOSApplicationRuntime) -> Result<Data, Error> {
        do {
            let data = try JSONSerialization.data(withJSONObject: payload)
            return executeRaw(data, runtime: runtime)
        } catch {
            return .failure(error)
        }
    }

    nonisolated private static func executeRaw(_ data: Data, runtime: IOSApplicationRuntime) -> Result<Data, Error> {
        do {
            let command = try JSONDecoder().decode(AgentCoreJSONValue.self, from: data)
            let result = try runtime.executeAgentCommand(command)
            let encoded = try JSONEncoder().encode(result)
            return .success(encoded)
        } catch {
            return .failure(error)
        }
    }
}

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

private extension AppleSecurityPolicyState {
    @MainActor
    static func localFallback() -> AppleSecurityPolicyState {
        var state = AppleSecurityPolicyState()
        let storedProfile = MacAssistantPreferences.defaultPermissionProfile
        state.defaultPermissionProfile = AppleUnifiedPermissionProfile(rawValue: storedProfile) ?? .cautious
        state.memoryAutoRecall = MacAssistantPreferences.memoryEnabled
        state.retrievalEnabled = MacAssistantPreferences.retrievalEnabled
        state.usingLocalFallback = true
        return state
    }
}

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
    @State private var policy = AppleSecurityPolicyState.localFallback()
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
            .disabled(policy.usingLocalFallback || isLoading || pendingMutationTask != nil)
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
        AppleConnectionTrustSection(entries: policy.connectionTrustTiers, update: updateConnectionTrustTier)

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
                ForEach(ApplePiiRedactionMode.allCases) { mode in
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
                ForEach(AppleUnifiedPermissionProfile.allCases) { profile in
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
            ForEach(AppleToolCapabilityDomain.allCases) { domain in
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
                                patchPolicy(["domain_policies": [domain.rawValue: decision.rawValue]]) {
                                    $0.domainDecisions[domain] = decision
                                }
                            }
                        )
                    ) {
                        ForEach(AppleToolDomainDecision.allCases) { decision in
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
            if let decoded = AppleSecurityPolicyState.decode(from: data) {
                policy = decoded
                errorMessage = nil
            } else {
                errorMessage = MacApplicationPortError.invalidResponse.localizedDescription
            }
        case .failure(let error):
            errorMessage = error.localizedDescription
            policy = AppleSecurityPolicyState.localFallback()
        }
    }

    private func syncLocalPreferences(from state: AppleSecurityPolicyState) {
        MacAssistantPreferences.setDefaultPermissionProfile(state.defaultPermissionProfile.rawValue)
        MacAssistantPreferences.setMemoryEnabled(state.memoryAutoRecall)
        MacAssistantPreferences.setRetrievalEnabled(state.retrievalEnabled)
    }

    private func enqueueMutation(rollbackPolicy: AppleSecurityPolicyState, commandData: Data) {
        pendingMutationTask = Task { @MainActor in
            defer { pendingMutationTask = nil }
            let result = await Task.detached(priority: .userInitiated) {
                Self.executeRaw(commandData)
            }.value
            switch result {
            case .success(let data):
                if let decoded = AppleSecurityPolicyState.decode(from: data) {
                    policy = decoded
                    syncLocalPreferences(from: decoded)
                    errorMessage = nil
                } else {
                    policy = rollbackPolicy
                    syncLocalPreferences(from: rollbackPolicy)
                    errorMessage = MacApplicationPortError.invalidResponse.localizedDescription
                }
            case .failure(let error):
                errorMessage = error.localizedDescription
                let reloadResult = await Task.detached(priority: .userInitiated) {
                    Self.executeCommand(["type": "security_policy_get"])
                }.value
                if case .success(let data) = reloadResult,
                   let decoded = AppleSecurityPolicyState.decode(from: data) {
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
        optimistic: (inout AppleSecurityPolicyState) -> Void
    ) {
        let previous = policy
        optimistic(&policy)
        var payload: [String: Any] = ["type": "security_policy_patch"]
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

    private func updateConnectionTrustTier(id: String, tier: AppleDataTrustTier) {
        patchPolicy(["connection_trust_tiers": [id: tier.rawValue]]) {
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

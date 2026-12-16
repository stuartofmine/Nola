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
    @State private var policy = AppleSecurityPolicyState()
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
        AppleConnectionTrustSection(entries: policy.connectionTrustTiers, update: updateConnectionTrustTier)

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
                ForEach(ApplePiiRedactionMode.allCases) { mode in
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
                ForEach(AppleUnifiedPermissionProfile.allCases) { profile in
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
            ForEach(AppleToolCapabilityDomain.allCases) { domain in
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
                                patchPolicy(["domain_policies": [domain.rawValue: decision.rawValue]])
                            }
                        )
                    ) {
                        ForEach(AppleToolDomainDecision.allCases) { decision in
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
            if let decoded = AppleSecurityPolicyState.decode(from: data) {
                policy = decoded
                if !preservingError {
                    errorMessage = nil
                }
            } else {
                policy = AppleSecurityPolicyState()
                errorMessage = IOSApplicationRuntimeError.invalidResponse.localizedDescription
            }
        case .failure(let error):
            policy = AppleSecurityPolicyState()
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
                guard let decoded = AppleSecurityPolicyState.decode(from: data) else {
                    policy = AppleSecurityPolicyState()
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

    private func updateConnectionTrustTier(id: String, tier: AppleDataTrustTier) {
        if let idx = policy.connectionTrustTiers.firstIndex(where: { $0.id == id }) {
            policy.connectionTrustTiers[idx].trustTier = tier
        }
        patchPolicy(["connection_trust_tiers": [id: tier.rawValue]])
    }

    private func updateDataSourceDisclosure(id: String, allowCloud: Bool) {
        if let idx = policy.dataSourceDisclosures.firstIndex(where: { $0.id == id }) {
            policy.dataSourceDisclosures[idx].allowCloudContext = allowCloud
        }
        patchPolicy(["data_source_privacy": [id: allowCloud ? "allow-cloud-context" : "local-only"]])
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

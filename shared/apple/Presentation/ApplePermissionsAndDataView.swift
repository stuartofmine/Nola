// SPDX-License-Identifier: Apache-2.0
// Unified cross-platform Permissions & Data Access Control view backed by Rust Core
// `security_policy_get` / `security_policy_patch` / `security_policy_revoke_rule`.

import SwiftUI

#if os(macOS)
typealias MacPermissionsAndDataSettingsView = ApplePermissionsAndDataView
#elseif os(iOS)
typealias IOSPermissionsAndDataView = ApplePermissionsAndDataView
#endif

nonisolated private func applePermText(_ suffix: String, _ fallback: String) -> String {
    #if os(macOS)
    let key = suffix.hasPrefix("settings.permissions.") ? "mac." + suffix : suffix
    #else
    let key = suffix
    #endif
    let localized = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    if localized != key { return localized }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

private enum ApplePermissionsTab: String, CaseIterable, Identifiable {
    case dataBoundary, toolPermissions, savedRules
    var id: String { rawValue }
    var title: String {
        switch self {
        case .dataBoundary: return applePermText("settings.permissions.tab.data_boundary", "Data Boundary")
        case .toolPermissions: return applePermText("settings.permissions.tab.tool_permissions", "Tool Permissions")
        case .savedRules: return applePermText("settings.permissions.tab.saved_rules", "Saved Rules")
        }
    }
}

private extension View {
    @ViewBuilder
    func platformPermissionToggleStyle() -> some View {
        #if os(macOS)
        self.toggleStyle(.macSwitch)
        #else
        self
        #endif
    }
}

@MainActor
private enum ApplePermissionsPolicyCache {
    static var policy: AppleSecurityPolicyState?
}

struct ApplePermissionsAndDataView: View {
    #if os(iOS)
    @EnvironmentObject var container: ServiceContainer
    #endif

    @State private var selectedTab: ApplePermissionsTab = .dataBoundary
    @State private var policy: AppleSecurityPolicyState
    @State private var isLoading = false
    @State private var isRefreshing = false
    @State private var errorMessage: String?
    @State private var newBashPrefix = ""
    @State private var pendingMutationTask: Task<Void, Never>?

    init() {
        _policy = State(initialValue: ApplePermissionsPolicyCache.policy ?? Self.initialFallbackPolicy())
    }

    #if os(iOS)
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
    #endif

    private var isUpdatingPolicy: Bool { pendingMutationTask != nil }
    private var policyLocked: Bool { policy.usingLocalFallback || isLoading || isUpdatingPolicy }

    @MainActor
    private static func initialFallbackPolicy() -> AppleSecurityPolicyState {
        var state = AppleSecurityPolicyState()
        #if os(macOS)
        let storedProfile = MacAssistantPreferences.defaultPermissionProfile
        state.defaultPermissionProfile = AppleUnifiedPermissionProfile(rawValue: storedProfile) ?? .cautious
        state.memoryAutoRecall = MacAssistantPreferences.memoryEnabled
        state.retrievalEnabled = MacAssistantPreferences.retrievalEnabled
        state.usingLocalFallback = true
        #endif
        return state
    }

    var body: some View {
        let content = VStack(spacing: 0) {
            headerSection
            Form {
                switch selectedTab {
                case .dataBoundary:
                    dataBoundarySections.disabled(policyLocked)
                    #if os(iOS)
                    localDataSection
                    #endif
                case .toolPermissions:
                    toolPermissionsSections.disabled(policyLocked)
                case .savedRules:
                    savedRulesSections.disabled(policyLocked)
                }
            }
            #if os(macOS)
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            #else
            .scrollContentBackground(.hidden)
            .background(NolaPageBackground())
            #endif
        }

        #if os(macOS)
        content
            .task { await loadPolicy() }
        #else
        content
            .background(NolaPageBackground())
            .navigationTitle(applePermText("settings.navigation.permissionsAndData", "Permissions & Data"))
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
        #endif
    }

    private var headerSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            #if os(macOS)
            HStack(spacing: 0) {
                MacSegmentedTabBar(
                    options: ApplePermissionsTab.allCases,
                    selection: $selectedTab,
                    title: \.title
                )
                .accessibilityIdentifier("settings.permissions.tab_picker")
                Spacer(minLength: 0)
            }
            #else
            Picker("", selection: $selectedTab) {
                ForEach(ApplePermissionsTab.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .accessibilityIdentifier("settings.permissions.tab_picker")
            #endif

            if let errorMessage, !errorMessage.isEmpty {
                #if os(macOS)
                MacInlineNotice(
                    title: applePermText("settings.permissions.error.title", "Could not sync security policy"),
                    message: errorMessage,
                    kind: .failure,
                    dismiss: { self.errorMessage = nil }
                )
                #else
                iosBanner(message: errorMessage, isError: true) { self.errorMessage = nil }
                #endif
            }

            #if os(iOS)
            if let operationMessage, !operationMessage.isEmpty {
                iosBanner(message: operationMessage, isError: operationIsError) {
                    withAnimation(DesignTokens.responsiveAnimation) { self.operationMessage = nil }
                }
            }
            #endif

            if policy.usingLocalFallback {
                Text(applePermText("settings.permissions.fallback_notice", "Showing local defaults. Changes will sync once the Nola Application Service is running."
                ))
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        }
        #if os(macOS)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 20)
        .padding(.top, 14)
        #else
        .padding(.horizontal, 16)
        .padding(.top, 10)
        #endif
        .padding(.bottom, 6)
    }

    #if os(iOS)
    private func iosBanner(message: String, isError: Bool, dismiss: @escaping () -> Void) -> some View {
        let tint = isError ? DesignTokens.dangerColor : DesignTokens.successColor
        return HStack(alignment: .top, spacing: 8) {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .font(.caption.weight(.semibold))
                .foregroundStyle(tint)
            Text(message)
                .font(.caption)
                .foregroundStyle(DesignTokens.contentColor)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: dismiss) {
                Image(systemName: "xmark")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close action"))
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(tint.opacity(0.1)))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(tint.opacity(0.28), lineWidth: 0.75))
    }
    #endif

    // MARK: - Tab 1: Data Boundary

    @ViewBuilder
    private var dataBoundarySections: some View {
        AppleConnectionTrustSection(entries: policy.connectionTrustTiers, update: updateConnectionTrustTier)

        Section(applePermText("settings.permissions.section.privacy_memory", "Privacy & Memory Defaults")) {
            Picker(
                applePermText("settings.permissions.pii_mode", "PII redaction"),
                selection: Binding(
                    get: { policy.piiRedactionMode },
                    set: { mode in patchPolicy(["pii_redaction_mode": mode.rawValue]) { $0.piiRedactionMode = mode } }
                )
            ) {
                ForEach(ApplePiiRedactionMode.allCases) { Text($0.title).tag($0) }
            }

            Toggle(
                applePermText("settings.permissions.memory_auto_recall", "Auto-recall long-term memory by default"),
                isOn: Binding(
                    get: { policy.memoryAutoRecall },
                    set: { enabled in
                        #if os(macOS)
                        MacAssistantPreferences.setMemoryEnabled(enabled)
                        #endif
                        patchPolicy(["auto_recall_memory_default": enabled]) { $0.memoryAutoRecall = enabled }
                    }
                )
            )
            .platformPermissionToggleStyle()

            Toggle(
                applePermText("settings.permissions.retrieval_default", "Use indexed retrieval by default"),
                isOn: Binding(
                    get: { policy.retrievalEnabled },
                    set: { enabled in
                        #if os(macOS)
                        MacAssistantPreferences.setRetrievalEnabled(enabled)
                        #endif
                        patchPolicy(["retrieval_default": ["mode": enabled ? "auto" : "off"]]) { $0.retrievalEnabled = enabled }
                    }
                )
            )
            .platformPermissionToggleStyle()
        }

        Section(applePermText("settings.permissions.section.data_sources", "Data Source Cloud Disclosure")) {
            if policy.dataSourceDisclosures.isEmpty {
                Text(applePermText("settings.permissions.data_sources.empty", "No data sources configured yet. New data sources default to local-only."
                ))
                .font(.footnote)
                .foregroundStyle(.secondary)
            } else {
                ForEach(policy.dataSourceDisclosures) { source in
                    Toggle(isOn: Binding(
                        get: { source.allowCloudContext },
                        set: { updateDataSourceDisclosure(id: source.id, allowCloud: $0) }
                    )) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(source.name)
                            Text(source.allowCloudContext
                                ? applePermText("settings.permissions.disclosure.allow_cloud", "Allow cloud context")
                                : applePermText("settings.permissions.disclosure.local_only", "Local only"))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .platformPermissionToggleStyle()
                }
            }
        }
    }

    // MARK: - Tab 2: Tool Permissions

    @ViewBuilder
    private var toolPermissionsSections: some View {
        Section {
            Picker(
                applePermText("settings.permissions.default_profile", "Default permission mode"),
                selection: Binding(
                    get: { policy.defaultPermissionProfile },
                    set: { profile in
                        #if os(macOS)
                        MacAssistantPreferences.setDefaultPermissionProfile(profile.rawValue)
                        #endif
                        patchPolicy(["default_permission_profile": profile.rawValue]) { $0.defaultPermissionProfile = profile }
                    }
                )
            ) {
                ForEach(AppleUnifiedPermissionProfile.allCases) { Text($0.title).tag($0) }
            }
            .accessibilityIdentifier("settings.permissions.default_profile")

            #if os(macOS)
            Text(policy.defaultPermissionProfile.detail).font(.caption).foregroundStyle(.secondary)
            #endif

            Toggle(
                applePermText("settings.permissions.local_dev_tools", "Enable local developer tools"),
                isOn: Binding(
                    get: { policy.localDevToolsEnabled },
                    set: { enabled in patchPolicy(["enable_local_dev_tools": enabled]) { $0.localDevToolsEnabled = enabled } }
                )
            )
            .platformPermissionToggleStyle()
        } header: {
            Text(applePermText("settings.permissions.section.default_profile", "Default Permission Profile"))
        } footer: {
            #if os(iOS)
            Text(policy.defaultPermissionProfile.detail)
            #endif
        }

        Section(applePermText("settings.permissions.section.domain_matrix", "Capability Domain Matrix")) {
            ForEach(AppleToolCapabilityDomain.allCases) { domain in
                HStack(spacing: 10) {
                    Image(systemName: domain.symbol)
                        .foregroundStyle(.secondary)
                        .frame(width: 20)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(domain.title).font(.subheadline.weight(.medium))
                        Text(domain.detail).font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 8)
                    Picker(domain.title, selection: Binding(
                        get: { policy.domainDecisions[domain] ?? .ask },
                        set: { decision in
                            patchPolicy(["domain_policies": [domain.rawValue: decision.rawValue]]) {
                                $0.domainDecisions[domain] = decision
                            }
                        }
                    )) {
                        ForEach(AppleToolDomainDecision.allCases) { Text($0.title).tag($0) }
                    }
                    .labelsHidden()
                    #if os(macOS)
                    .frame(width: 110)
                    #else
                    .pickerStyle(.menu)
                    #endif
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
                Text(applePermText("settings.permissions.saved_rules.empty", "No saved \"Always Allow\" rules yet."))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(policy.savedRules) { rule in
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(rule.toolPattern).font(.subheadline.monospaced().weight(.medium))
                                Text(rule.action.uppercased())
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1.5)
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
                        Spacer(minLength: 8)
                        Button(applePermText("settings.permissions.revoke", "Revoke"), role: .destructive) {
                            revokeRule(id: rule.id)
                        }
                        #if os(macOS)
                        .buttonStyle(MacActionButtonStyle())
                        #else
                        .buttonStyle(.bordered)
                        #endif
                        .controlSize(.small)
                    }
                }
            }
        } header: {
            HStack {
                Text(applePermText("settings.permissions.section.saved_rules", "Saved Always-Allow Rules"))
                Spacer()
                if !policy.savedRules.isEmpty {
                    Button(applePermText("settings.permissions.clear_all", "Clear All"), role: .destructive) {
                        clearAllRules()
                    }
                    #if os(macOS)
                    .buttonStyle(.borderless)
                    .controlSize(.small)
                    #else
                    .font(.caption.weight(.semibold))
                    #endif
                }
            }
        }

        Section {
            #if os(macOS)
            Text(applePermText("settings.permissions.bash_prefixes.detail", "Shell command prefixes approved for automatic execution inside the workspace."))
                .font(.caption)
                .foregroundStyle(.secondary)
            #endif
            HStack(spacing: 8) {
                TextField(
                    applePermText("settings.permissions.bash_prefixes.placeholder", "e.g. git status, cargo test"),
                    text: $newBashPrefix
                )
                #if os(macOS)
                .textFieldStyle(.roundedBorder)
                #else
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                #endif
                .onSubmit { addBashPrefix() }

                Button(applePermText("settings.permissions.add", "Add")) { addBashPrefix() }
                    #if os(macOS)
                    .buttonStyle(MacActionButtonStyle())
                    #else
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    #endif
                    .disabled(newBashPrefix.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }

            if policy.bashPrefixes.isEmpty {
                Text(applePermText("settings.permissions.bash_prefixes.empty", "No custom command prefixes configured."))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(policy.bashPrefixes, id: \.self) { prefix in
                    HStack {
                        Text(prefix).font(.subheadline.monospaced())
                        Spacer()
                        Button(applePermText("settings.permissions.remove", "Remove"), role: .destructive) {
                            removeBashPrefix(prefix)
                        }
                        #if os(macOS)
                        .buttonStyle(.borderless)
                        .controlSize(.small)
                        #else
                        .font(.footnote)
                        #endif
                    }
                }
            }
        } header: {
            Text(applePermText("settings.permissions.section.bash_prefixes", "Allowed Command Prefixes"))
        } footer: {
            #if os(iOS)
            Text(applePermText("settings.permissions.bash_prefixes.detail", "Shell command prefixes approved for automatic execution inside the workspace."))
            #endif
        }
    }

    // MARK: - Rust Core IPC

    private func syncLocalPreferences(from state: AppleSecurityPolicyState) {
        #if os(macOS)
        MacAssistantPreferences.setDefaultPermissionProfile(state.defaultPermissionProfile.rawValue)
        MacAssistantPreferences.setMemoryEnabled(state.memoryAutoRecall)
        MacAssistantPreferences.setRetrievalEnabled(state.retrievalEnabled)
        #endif
    }

    private func executeCoreRaw(_ data: Data) async -> Result<Data, Error> {
        #if os(macOS)
        return await Task.detached(priority: .userInitiated) {
            do { return .success(try MacApplicationPort.shared.executeRawCommand(data)) }
            catch { return .failure(error) }
        }.value
        #else
        let runtime = container.applicationRuntime
        return await Task.detached(priority: .userInitiated) {
            do {
                let command = try JSONDecoder().decode(AgentCoreJSONValue.self, from: data)
                let result = try runtime.executeAgentCommand(command)
                return .success(try JSONEncoder().encode(result))
            } catch {
                return .failure(error)
            }
        }.value
        #endif
    }

    private func executeCoreCommand(_ payload: [String: Any]) async -> Result<Data, Error> {
        guard let data = try? JSONSerialization.data(withJSONObject: payload) else {
            return .failure(CocoaError(.coderInvalidValue))
        }
        return await executeCoreRaw(data)
    }

    private func loadPolicy(preservingError: Bool = false) async {
        guard !isLoading, !isRefreshing, !isUpdatingPolicy || preservingError else { return }
        let isColdLoad = policy.usingLocalFallback
        if isColdLoad {
            isLoading = true
        } else {
            isRefreshing = true
        }
        defer {
            if isColdLoad {
                isLoading = false
            } else {
                isRefreshing = false
            }
        }
        let result = await executeCoreCommand(["type": "security_policy_get"])
        switch result {
        case .success(let data):
            if let decoded = AppleSecurityPolicyState.decode(from: data) {
                guard isColdLoad || !isUpdatingPolicy else { return }
                ApplePermissionsPolicyCache.policy = decoded
                policy = decoded
                if !preservingError { errorMessage = nil }
            } else {
                guard isColdLoad || !isUpdatingPolicy else { return }
                #if os(iOS)
                if isColdLoad {
                    policy = AppleSecurityPolicyState()
                }
                errorMessage = IOSApplicationRuntimeError.invalidResponse.localizedDescription
                #else
                errorMessage = MacApplicationPortError.invalidResponse.localizedDescription
                #endif
            }
        case .failure(let error):
            guard isColdLoad || !isUpdatingPolicy else { return }
            errorMessage = error.localizedDescription
            if isColdLoad {
                policy = Self.initialFallbackPolicy()
            }
        }
    }

    private func enqueueMutation(rollbackPolicy: AppleSecurityPolicyState, commandData: Data) {
        guard !policyLocked else { return }
        pendingMutationTask = Task { @MainActor in
            defer { pendingMutationTask = nil }
            let result = await executeCoreRaw(commandData)
            switch result {
            case .success(let data):
                if let decoded = AppleSecurityPolicyState.decode(from: data) {
                    ApplePermissionsPolicyCache.policy = decoded
                    policy = decoded
                    syncLocalPreferences(from: decoded)
                    errorMessage = nil
                } else {
                    policy = rollbackPolicy
                    syncLocalPreferences(from: rollbackPolicy)
                    #if os(macOS)
                    errorMessage = MacApplicationPortError.invalidResponse.localizedDescription
                    #else
                    errorMessage = IOSApplicationRuntimeError.invalidResponse.localizedDescription
                    #endif
                }
            case .failure(let error):
                errorMessage = error.localizedDescription
                let reloadResult = await executeCoreCommand(["type": "security_policy_get"])
                if case .success(let data) = reloadResult,
                   let decoded = AppleSecurityPolicyState.decode(from: data) {
                    ApplePermissionsPolicyCache.policy = decoded
                    policy = decoded
                    syncLocalPreferences(from: decoded)
                } else {
                    policy = rollbackPolicy
                    syncLocalPreferences(from: rollbackPolicy)
                }
            }
        }
    }

    private func patchPolicy(_ patch: [String: Any], optimistic: (inout AppleSecurityPolicyState) -> Void) {
        let previous = policy
        optimistic(&policy)
        var payload: [String: Any] = ["type": "security_policy_patch"]
        for (key, value) in patch { payload[key] = value }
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
        guard let data = try? JSONSerialization.data(withJSONObject: ["type": "security_policy_revoke_rule", "rule_id": id]) else {
            policy = previous; return
        }
        enqueueMutation(rollbackPolicy: previous, commandData: data)
    }

    private func clearAllRules() {
        let previous = policy
        policy.savedRules.removeAll()
        guard let data = try? JSONSerialization.data(withJSONObject: ["type": "security_policy_revoke_rule", "clear_all": true]) else {
            policy = previous; return
        }
        enqueueMutation(rollbackPolicy: previous, commandData: data)
    }

    private func addBashPrefix() {
        guard !policyLocked else { return }
        let trimmed = newBashPrefix.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !policy.bashPrefixes.contains(trimmed) else { newBashPrefix = ""; return }
        let nextPrefixes = policy.bashPrefixes + [trimmed]
        newBashPrefix = ""
        patchPolicy(["bash_prefixes": nextPrefixes]) { $0.bashPrefixes = nextPrefixes }
    }

    private func removeBashPrefix(_ prefix: String) {
        guard !policyLocked else { return }
        let nextPrefixes = policy.bashPrefixes.filter { $0 != prefix }
        patchPolicy(["bash_prefixes": nextPrefixes]) { $0.bashPrefixes = nextPrefixes }
    }

    // MARK: - iOS Local Data Management

    #if os(iOS)
    private var localDataSection: some View {
        Section(L10n.settingsSectionDataManagement) {
            HStack {
                Label(L10n.settingsLocalDataSize, systemImage: "internaldrive")
                Spacer()
                Text(localDataSize).font(.subheadline).foregroundStyle(.secondary)
            }
            Button(action: beginExport) {
                HStack(spacing: 10) {
                    if isExporting { ProgressView().controlSize(.small) }
                    else { Image(systemName: "square.and.arrow.up").foregroundStyle(DesignTokens.actionColor) }
                    Text(isExporting
                        ? NSLocalizedString("settings.data.exporting", value: "Preparing export…", comment: "Export in progress")
                        : L10n.settingsExportData)
                        .foregroundStyle(DesignTokens.contentColor)
                }
            }
            .disabled(isExporting || isClearingData)

            NavigationLink { PrivacyDisclosureView() } label: {
                Label(NSLocalizedString("privacy.disclosure.nav.title", value: "Privacy", comment: "Privacy disclosure title"), systemImage: "hand.raised.fill")
            }

            Button(role: .destructive) { showingClearDataAlert = true } label: {
                HStack(spacing: 10) {
                    if isClearingData { ProgressView().controlSize(.small) } else { Image(systemName: "trash") }
                    VStack(alignment: .leading, spacing: 2) {
                        Text(isClearingData
                            ? NSLocalizedString("settings.data.clearing", value: "Clearing data…", comment: "Clear data in progress")
                            : L10n.settingsClearAllData)
                        Text(NSLocalizedString("settings.data.clear.detail", value: "Remove conversations, memories, and connected data", comment: "Clear data detail"))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            .disabled(isExporting || isClearingData)
            .accessibilityIdentifier("settings.privacy.clear")
        }
    }

    private func refreshLocalDataSize() {
        let databaseURL = container.applicationRuntime.databaseURL
        Task.detached(priority: .utility) {
            let size = DataManager.computeDataSize(databaseURL: databaseURL)
            await MainActor.run { localDataSize = size }
        }
    }

    private func beginExport() {
        guard !isExporting, !isClearingData else { return }
        operationMessage = nil; operationIsError = false; isExporting = true
        Task { @MainActor in
            defer { isExporting = false }
            await Task.yield()
            do {
                guard let result = await container.dataManager.prepareExport() else { throw CocoaError(.fileWriteUnknown) }
                exportPartial = result.partial
                let data = result.data
                exportedFileURL = try await Task.detached(priority: .userInitiated) {
                    let formatter = DateFormatter()
                    formatter.locale = Locale(identifier: "en_US_POSIX")
                    formatter.dateFormat = "yyyy-MM-dd-HHmmss"
                    let targetURL = FileManager.default.temporaryDirectory.appendingPathComponent("Nola-Export-\(formatter.string(from: Date())).json")
                    try data.write(to: targetURL, options: .atomic)
                    return targetURL
                }.value
                exportCompleted = false; exportCompletionError = nil; showingExportSheet = true
                refreshLocalDataSize()
            } catch {
                operationIsError = true
                operationMessage = String(format: NSLocalizedString("settings.data.export_failed", value: "Could not create the export: %@", comment: "Export failed"), error.localizedDescription)
            }
        }
    }

    private func beginClearAllData() {
        guard !isClearingData, !isExporting else { return }
        operationMessage = nil; operationIsError = false; isClearingData = true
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
        if let exportedFileURL { try? FileManager.default.removeItem(at: exportedFileURL); self.exportedFileURL = nil }
        if let exportCompletionError {
            operationIsError = true
            operationMessage = String(format: NSLocalizedString("settings.data.export_failed", value: "Could not create the export: %@", comment: "Export failed"), exportCompletionError)
        } else if exportPartial {
            operationIsError = true
            operationMessage = NSLocalizedString("settings.data.export_partial", comment: "Incomplete export")
        } else if exportCompleted {
            operationIsError = false
            operationMessage = NSLocalizedString("settings.data.export_complete", value: "Export prepared successfully.", comment: "Export completed")
        } else {
            operationIsError = false; operationMessage = nil
        }
        exportCompleted = false; exportCompletionError = nil
    }
    #endif
}

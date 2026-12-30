// SPDX-License-Identifier: AGPL-3.0-only
// Permissions and data. Core holds every value and says what may be chosen.

import SwiftUI

#if os(macOS)
typealias MacPermissionsAndDataSettingsView = ApplePermissionsAndDataView
#elseif os(iOS)
typealias IOSPermissionsAndDataView = ApplePermissionsAndDataView
#endif

nonisolated private func words(_ key: String) -> String { ApplePermissionText(.current)(key) }

private enum ApplePermissionsTab: String, CaseIterable, Identifiable {
    case dataBoundary, toolPermissions, savedRules
    var id: String { rawValue }
    var title: String {
        switch self {
        case .dataBoundary: return words("tab.data_boundary")
        case .toolPermissions: return words("tab.tool_permissions")
        case .savedRules: return words("tab.saved_rules")
        }
    }
}

private extension View {
    @ViewBuilder func platformPermissionToggleStyle() -> some View {
        #if os(macOS)
        self.toggleStyle(.macSwitch)
        #else
        self
        #endif
    }

    @ViewBuilder func platformRowButtonStyle() -> some View {
        #if os(macOS)
        self.buttonStyle(MacActionButtonStyle()).controlSize(.small)
        #else
        self.buttonStyle(.borderless).font(.subheadline)
        #endif
    }
}

/// What a row changes, and under it what that means.
private struct PermissionRowLabel: View {
    let title: String
    var detail: String? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
            if let detail { Text(detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
        }
    }
}

struct ApplePermissionsAndDataView: View {
    /// Shown at once when the page opens again, then read anew.
    @MainActor private static var lastSeen: AppleSecurityPolicyState?

    #if os(iOS)
    @EnvironmentObject var container: ServiceContainer
    @State private var showingClearDataAlert = false; @State private var showingExportSheet = false
    @State private var exportedFileURL: URL?; @State private var exportPartial = false
    @State private var exportCompleted = false; @State private var exportCompletionError: String?
    @State private var isExporting = false; @State private var isClearingData = false
    @State private var localDataSize = "—"; @State private var operationMessage: String?; @State private var operationIsError = false
    #endif
    #if os(macOS)
    @Environment(\.openWindow) private var openWindow
    @State private var webSources = MacAssistantPreferences.retrievalEnabled
    #endif
    @State private var selectedTab: ApplePermissionsTab = .dataBoundary
    @State private var policy: AppleSecurityPolicyState? = Self.lastSeen
    @State private var failure: String?
    @State private var newBashPrefix = ""
    @State private var confirmingAllowAll = false
    @State private var confirmingRevokeAll = false
    /// Changes go to Core one after the other. Its answer to the last one is what the page shows.
    @State private var lastChange: Task<Void, Never>?
    @State private var changes = 0
    @State private var unanswered = 0

    var body: some View {
        let content = VStack(spacing: 0) {
            headerSection
            Form {
                if let policy {
                    switch selectedTab {
                    case .dataBoundary: dataBoundarySections(policy)
                    case .toolPermissions: toolPermissionsSections(policy)
                    case .savedRules: savedRulesSections(policy)
                    }
                }
                if selectedTab == .dataBoundary { localDataSection }
            }
            #if os(macOS)
            .formStyle(.grouped).scrollContentBackground(.hidden)
            #else
            .scrollContentBackground(.hidden).background(NolaPageBackground())
            #endif
        }
        .alert(words("allowAll.title"), isPresented: $confirmingAllowAll) {
            Button(String(localized: "Cancel"), role: .cancel) {}
            Button(words("allowAll.confirm"), role: .destructive) { setMode(.allowAll) }
        } message: { Text(words("allowAll.body")) }
        #if os(macOS)
        content.task { await load() }
        .onCoreChange([.permissions]) { Task { await load() } }
        #else
        content
            .background(NolaPageBackground())
            .navigationTitle(words("title"))
            .navigationBarTitleDisplayMode(.inline)
            .task { refreshLocalDataSize(); await load() }
            .onCoreChange([.permissions]) { Task { await load() } }
            .refreshable { refreshLocalDataSize(); await load() }
            .alert(L10n.settingsClearAllData, isPresented: $showingClearDataAlert) {
                Button(L10n.cancel, role: .cancel) {}
                Button(L10n.settingsClearAllData, role: .destructive) { beginClearAllData() }
            } message: { Text(L10n.settingsClearAllDataWarning) }
            .sheet(isPresented: $showingExportSheet, onDismiss: finishExportPresentation) {
                if let exportedFileURL {
                    ShareSheet(items: [exportedFileURL]) { completed, error in exportCompleted = completed; exportCompletionError = error?.localizedDescription }
                }
            }
        #endif
    }

    private var headerSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            #if os(macOS)
            HStack(spacing: 0) {
                MacSegmentedTabBar(options: ApplePermissionsTab.allCases, selection: $selectedTab, title: \.title)
                    .accessibilityIdentifier("settings.permissions.tab_picker")
                Spacer(minLength: 0)
            }
            if let failure {
                MacInlineNotice(message: failure, kind: .failure, actionTitle: words("reload"), action: { Task { await load() } },
                                dismiss: policy == nil ? nil : { self.failure = nil })
            }
            #else
            NolaSlidingTabs(
                items: ApplePermissionsTab.allCases, selected: selectedTab, title: \.title,
                identifier: { "settings.permissions.tab." + $0.rawValue }, select: { selectedTab = $0 }
            )
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("settings.permissions.tab_picker")
            if let failure {
                iosBanner(message: failure, isError: true, reload: { Task { await load() } }) { self.failure = nil }
            }
            if let operationMessage, !operationMessage.isEmpty {
                iosBanner(message: operationMessage, isError: operationIsError) { withAnimation(DesignTokens.responsiveAnimation) { self.operationMessage = nil } }
            }
            #endif
        }
        #if os(macOS)
        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 20).padding(.top, 14)
        #else
        .padding(.horizontal, 16).padding(.top, 10)
        #endif
        .padding(.bottom, 6)
    }

    #if os(iOS)
    private func iosBanner(message: String, isError: Bool, reload: (() -> Void)? = nil, dismiss: @escaping () -> Void) -> some View {
        let tint = isError ? DesignTokens.dangerColor : DesignTokens.successColor
        return HStack(alignment: .top, spacing: 8) {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill").font(.caption.weight(.semibold)).foregroundStyle(tint)
            Text(message).font(.caption).foregroundStyle(DesignTokens.contentColor).frame(maxWidth: .infinity, alignment: .leading)
            if let reload { Button(words("reload"), action: reload).font(.caption.weight(.semibold)).buttonStyle(.borderless) }
            Button(action: dismiss) { Image(systemName: "xmark").font(.caption2.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor) }
                .buttonStyle(.plain).accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close action"))
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(tint.opacity(0.1)))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(tint.opacity(0.28), lineWidth: 0.75))
    }
    #endif

    @ViewBuilder private func dataBoundarySections(_ policy: AppleSecurityPolicyState) -> some View {
        Section {
            if policy.connectionTrustTiers.isEmpty {
                Text(words("trustTier.noConnections")).font(.footnote).foregroundStyle(.secondary)
            } else {
                ForEach(policy.connectionTrustTiers) { entry in
                    Picker(entry.displayName, selection: Binding(get: { entry.trustTier }, set: { setTrustTier($0, for: entry.id) })) {
                        ForEach(AppleDataTrustTier.allCases) { Text($0.title).tag($0) }
                    }
                }
                DisclosureGroup(words("trustTier.compare")) {
                    ForEach(AppleDataTrustTier.allCases) { PermissionRowLabel(title: $0.title, detail: $0.detail).padding(.vertical, 2) }
                }
                .disclosureGroupStyle(AppleFullRowDisclosureStyle())
            }
        } header: { Text(words("trustTier.title")) } footer: {
            if !policy.connectionTrustTiers.isEmpty { Text(words("trustTier.subtitle")) }
        }
        Section(words("privacy.title")) {
            Picker(selection: Binding(
                get: { policy.piiRedactionMode }, set: { mode in change(["pii_redaction_mode": mode.rawValue]) { $0.piiRedactionMode = mode } }
            )) { ForEach(ApplePiiRedactionMode.allCases) { Text($0.title).tag($0) } } label: {
                PermissionRowLabel(title: words("pii.label"), detail: words("pii.hint"))
            }
            Toggle(isOn: Binding(
                get: { policy.memoryAutoRecall }, set: { on in change(["auto_recall_memory_default": on]) { $0.memoryAutoRecall = on } }
            )) { PermissionRowLabel(title: words("memoryDefault"), detail: words("memoryHint")) }.platformPermissionToggleStyle()
            #if os(macOS)
            // Only the Mac has web pages of its own to bring along.
            Toggle(words("webSourcesDefault"), isOn: Binding(
                get: { webSources }, set: { webSources = $0; MacAssistantPreferences.setRetrievalEnabled($0) }
            )).platformPermissionToggleStyle()
            #endif
        }
        Section {
            if policy.dataSourceDisclosures.isEmpty {
                Text(words("dataSources.empty")).font(.footnote).foregroundStyle(.secondary)
            } else {
                ForEach(policy.dataSourceDisclosures) { source in
                    Toggle(isOn: Binding(get: { source.allowCloudContext }, set: { setCloudUse($0, for: source.id) })) {
                        PermissionRowLabel(title: source.name, detail: words(source.allowCloudContext ? "dataSources.allowCloud" : "dataSources.localOnly"))
                    }.platformPermissionToggleStyle()
                }
            }
        } header: { Text(words("dataSources.title")) } footer: {
            if !policy.dataSourceDisclosures.isEmpty { Text(words("dataSources.subtitle")) }
        }
    }

    @ViewBuilder private func toolPermissionsSections(_ policy: AppleSecurityPolicyState) -> some View {
        Section {
            Picker(selection: Binding(
                get: { policy.defaultPermissionProfile }, set: { mode in if mode == .allowAll { confirmingAllowAll = true } else { setMode(mode) } }
            )) { ForEach(ApplePermissionMode.allCases) { Text($0.title).tag($0) } } label: {
                PermissionRowLabel(title: words("mode.title"), detail: policy.defaultPermissionProfile.detail)
            }.accessibilityIdentifier("settings.permissions.default_profile")
            Toggle(isOn: Binding(
                get: { policy.localDevToolsEnabled }, set: { on in change(["enable_local_dev_tools": on]) { $0.localDevToolsEnabled = on } }
            )) { PermissionRowLabel(title: words("devTools.label"), detail: words("devTools.hint")) }.platformPermissionToggleStyle()
        }
        Section {
            ForEach(AppleToolCapabilityDomain.allCases) { domain in
                HStack(spacing: 10) {
                    Image(systemName: domain.symbol).foregroundStyle(.secondary).frame(width: 20).accessibilityHidden(true)
                    PermissionRowLabel(title: domain.title, detail: domain.detail)
                    Spacer(minLength: 8)
                    Picker(domain.title, selection: Binding(
                        get: { policy.domainDecisions[domain] ?? .ask },
                        set: { decision in change(["domain_policies": [domain.rawValue: decision.rawValue]]) { $0.domainDecisions[domain] = decision } }
                    )) { ForEach(policy.domainChoices[domain] ?? []) { Text($0.title).tag($0) } }
                        .labelsHidden().pickerStyle(.menu).fixedSize()
                        .accessibilityIdentifier("settings.permissions.domain." + domain.rawValue)
                }.padding(.vertical, 2)
            }
        } header: { Text(words("matrix.title")) } footer: { Text(words("matrix.subtitle")) }
    }

    @ViewBuilder private func savedRulesSections(_ policy: AppleSecurityPolicyState) -> some View {
        Section {
            if policy.savedRules.isEmpty {
                Text(words("rules.empty")).font(.footnote).foregroundStyle(.secondary)
            }
            ForEach(policy.savedRules) { rule in
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(rule.toolTitle).font(.subheadline)
                        if let subject = rule.subject, !subject.isEmpty {
                            Text(verbatim: subject).font(.caption.monospaced()).lineLimit(2).truncationMode(.middle)
                        }
                        if !rule.scope.isEmpty {
                            Text(verbatim: rule.scope).font(.caption).foregroundStyle(.secondary).lineLimit(2).truncationMode(.middle)
                        }
                    }
                    Spacer(minLength: 8)
                    Button(words("rules.revoke"), role: .destructive) { revoke(rule.id) }.platformRowButtonStyle()
                }
            }
            if policy.savedRules.count > 1 {
                Button(words("rules.clearAll"), role: .destructive) { confirmingRevokeAll = true }.platformRowButtonStyle()
                    .alert(words("rules.clearAllTitle"), isPresented: $confirmingRevokeAll) {
                        Button(String(localized: "Cancel"), role: .cancel) {}
                        Button(words("rules.clearAll"), role: .destructive) { revoke(nil) }
                    } message: { Text(words("rules.clearAllBody")) }
            }
        } header: { Text(words("rules.title")) } footer: {
            if !policy.savedRules.isEmpty { Text(words("rules.subtitle")) }
        }
        Section {
            ForEach(policy.bashPrefixes, id: \.self) { prefix in
                HStack(spacing: 10) {
                    Text(prefix).font(.subheadline.monospaced())
                    Spacer(minLength: 8)
                    Button(words("prefixes.remove"), role: .destructive) { removePrefix(prefix) }.platformRowButtonStyle()
                }
            }
            HStack(spacing: 8) {
                TextField(words("prefixes.title"), text: $newBashPrefix, prompt: Text(words("prefixes.example")))
                    .labelsHidden().font(.subheadline.monospaced())
                    #if os(iOS)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    #endif
                    .onSubmit(addPrefix)
                Button(words("prefixes.add"), action: addPrefix).platformRowButtonStyle()
                    .disabled(newBashPrefix.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        } header: { Text(words("prefixes.title")) } footer: { Text(words("prefixes.hint")) }
    }

    private func execute(_ command: [String: Any]) async -> AppleSecurityPolicyState? {
        guard let data = try? JSONSerialization.data(withJSONObject: command) else { return nil }
        #if os(macOS)
        let answer = await Task.detached(priority: .userInitiated) { try? MacApplicationPort.shared.executeRawCommand(data) }.value
        #else
        let runtime = container.applicationRuntime
        let answer = await Task.detached(priority: .userInitiated) { () -> Data? in
            guard let command = try? AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: data) else { return nil }
            return try? AppleJSONCodec.encoder.encode(runtime.executeAgentCommand(command))
        }.value
        #endif
        return answer.flatMap(AppleSecurityPolicyState.decode(from:))
    }

    private func load(keeping message: String? = nil) async {
        guard unanswered == 0 else { return }
        let asked = changes
        let answer = await execute(["type": "security_policy_get"])
        // A change made in the meantime brings its own answer.
        guard unanswered == 0, asked == changes else { return }
        if let answer { show(answer) }
        failure = message ?? (answer == nil ? words("loadError") : nil)
        #if os(macOS)
        webSources = MacAssistantPreferences.retrievalEnabled
        #endif
    }

    private func show(_ answer: AppleSecurityPolicyState) {
        Self.lastSeen = answer
        if policy != answer { policy = answer }
    }

    /// Shows the choice at once and lets Core confirm it.
    private func send(_ command: [String: Any], showing edit: (inout AppleSecurityPolicyState) -> Void) {
        guard var edited = policy else { return }
        edit(&edited)
        policy = edited; failure = nil; changes += 1; unanswered += 1
        let (mine, earlier) = (changes, lastChange)
        lastChange = Task { @MainActor in
            await earlier?.value
            let answer = await execute(command)
            unanswered -= 1
            if let answer { if mine == changes { show(answer) } } else { failure = words("saveError"); await load(keeping: failure) }
            #if os(macOS)
            // Open chats use the default mode and the memory default from here.
            MacAssistantPreferences.invalidateCache()
            NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            #endif
        }
    }

    private func change(_ fields: [String: Any], showing edit: (inout AppleSecurityPolicyState) -> Void) {
        send(fields.merging(["type": "security_policy_patch"]) { $1 }, showing: edit)
    }

    private func setMode(_ mode: ApplePermissionMode) {
        change(["default_permission_profile": mode.rawValue]) { $0.defaultPermissionProfile = mode }
    }
    private func setTrustTier(_ tier: AppleDataTrustTier, for id: String) {
        change(["connection_trust_tiers": [id: tier.rawValue]]) { policy in
            if let row = policy.connectionTrustTiers.firstIndex(where: { $0.id == id }) { policy.connectionTrustTiers[row].trustTier = tier }
        }
    }
    private func setCloudUse(_ allowed: Bool, for id: String) {
        change(["data_source_privacy": [id: allowed ? "allow-cloud-context" : "local-only"]]) { policy in
            if let row = policy.dataSourceDisclosures.firstIndex(where: { $0.id == id }) { policy.dataSourceDisclosures[row].allowCloudContext = allowed }
        }
    }
    private func removePrefix(_ prefix: String) {
        change(["bash_prefixes_remove": [prefix]]) { $0.bashPrefixes.removeAll { $0 == prefix } }
    }
    private func addPrefix() {
        let prefix = newBashPrefix.trimmingCharacters(in: .whitespacesAndNewlines)
        newBashPrefix = ""
        guard let known = policy?.bashPrefixes, !prefix.isEmpty, !known.contains(prefix) else { return }
        change(["bash_prefixes_add": [prefix]]) { $0.bashPrefixes.append(prefix) }
    }
    /// One saved rule, or all of them.
    private func revoke(_ id: String?) {
        let target: [String: Any] = id.map { ["rule_id": $0] } ?? ["clear_all": true]
        send(target.merging(["type": "security_policy_revoke_rule"]) { $1 }) { policy in policy.savedRules.removeAll { id == nil || $0.id == id } }
    }

    #if os(macOS)
    private var localDataSection: some View {
        Section {
            HStack {
                PermissionRowLabel(title: String(localized: "mac.window.data_management"),
                                   detail: String(localized: "mac.settings.data_management.summary", defaultValue: "Back up, restore, or clear local Nola data."))
                Spacer(minLength: 8)
                Button(String(localized: "Open")) { openWindow(id: "data-management") }.buttonStyle(MacActionButtonStyle())
            }
        }
    }
    #endif

    #if os(iOS)
    private var localDataSection: some View {
        Section(L10n.settingsSectionDataManagement) {
            HStack { Label(L10n.settingsLocalDataSize, systemImage: "internaldrive"); Spacer(); Text(localDataSize).font(.subheadline).foregroundStyle(.secondary) }
            Button(action: beginExport) {
                HStack(spacing: 10) {
                    if isExporting { ProgressView().controlSize(.small) } else { Image(systemName: "square.and.arrow.up").foregroundStyle(DesignTokens.actionColor) }
                    Text(isExporting ? NSLocalizedString("settings.data.exporting", value: "Preparing export…", comment: "Export in progress") : L10n.settingsExportData).foregroundStyle(DesignTokens.contentColor)
                }
            }.disabled(isExporting || isClearingData)
            NavigationLink { PrivacyDisclosureView() } label: {
                Label(NSLocalizedString("privacy.disclosure.nav.title", value: "Privacy", comment: "Privacy disclosure title"), systemImage: "hand.raised.fill")
            }
            Button(role: .destructive) { showingClearDataAlert = true } label: {
                HStack(spacing: 10) {
                    if isClearingData { ProgressView().controlSize(.small) } else { Image(systemName: "trash") }
                    VStack(alignment: .leading, spacing: 2) {
                        Text(isClearingData ? NSLocalizedString("settings.data.clearing", value: "Clearing data…", comment: "Clear data in progress") : L10n.settingsClearAllData)
                        Text(NSLocalizedString("settings.data.clear.detail", value: "Remove conversations, memories, and connected data", comment: "Clear data detail")).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }.disabled(isExporting || isClearingData).accessibilityIdentifier("settings.privacy.clear")
        }
    }

    private func refreshLocalDataSize() {
        let url = container.applicationRuntime.databaseURL
        Task.detached(priority: .utility) { let size = DataManager.computeDataSize(databaseURL: url); await MainActor.run { localDataSize = size } }
    }

    private func beginExport() {
        guard !isExporting, !isClearingData else { return }
        operationMessage = nil; operationIsError = false; isExporting = true
        Task { @MainActor in
            defer { isExporting = false }
            await Task.yield()
            do {
                guard let result = await container.dataManager.prepareExport() else { throw CocoaError(.fileWriteUnknown) }
                exportPartial = result.partial; let data = result.data
                exportedFileURL = try await Task.detached(priority: .userInitiated) {
                    let f = DateFormatter(); f.locale = Locale(identifier: "en_US_POSIX"); f.dateFormat = "yyyy-MM-dd-HHmmss"
                    let target = FileManager.default.temporaryDirectory.appendingPathComponent("Nola-Export-\(f.string(from: Date())).json")
                    try data.write(to: target, options: .atomic); return target
                }.value
                exportCompleted = false; exportCompletionError = nil; showingExportSheet = true; refreshLocalDataSize()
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
            let cleared = await SettingsView.clearLocalData(container: container); refreshLocalDataSize()
            operationIsError = !cleared
            operationMessage = cleared ? NSLocalizedString("settings.data.clear_complete", value: "Local data was cleared.", comment: "Clear data completed")
                : NSLocalizedString("settings.data.clear_partial", value: "Some local data could not be removed. Review the remaining conversations and data sources.", comment: "Clear data partially completed")
        }
    }

    private func finishExportPresentation() {
        if let exportedFileURL { try? FileManager.default.removeItem(at: exportedFileURL); self.exportedFileURL = nil }
        if let exportCompletionError {
            operationIsError = true
            operationMessage = String(format: NSLocalizedString("settings.data.export_failed", value: "Could not create the export: %@", comment: "Export failed"), exportCompletionError)
        } else if exportPartial { operationIsError = true; operationMessage = NSLocalizedString("settings.data.export_partial", comment: "Incomplete export") }
        else if exportCompleted { operationIsError = false; operationMessage = NSLocalizedString("settings.data.export_complete", value: "Export prepared successfully.", comment: "Export completed") }
        else { operationIsError = false; operationMessage = nil }
        exportCompleted = false; exportCompletionError = nil
    }
    #endif
}

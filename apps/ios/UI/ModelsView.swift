// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements ModelsView logic in the iOS UI layer.
// - Interfaces:
//   - ModelsView
// - APIs:
//   - none
//
import Combine
import SwiftUI

private func mLoc(_ key: String, _ value: String) -> String { NSLocalizedString(key, value: value, comment: "") }
private func mFmt(_ key: String, _ value: String, _ args: CVarArg...) -> String { String(format: mLoc(key, value), arguments: args) }
private func optionalPresented<T>(_ binding: Binding<T?>) -> Binding<Bool> {
    Binding(get: { binding.wrappedValue != nil }, set: { if !$0 { binding.wrappedValue = nil } })
}

@MainActor
private enum IOSModelsViewCache {
    static var models: [ModelInfo] = []
    static var selectedModel: ModelInfo? = nil
    static var hostAgentSettings: WebAgentProvider.HostAgentSettings? = nil
    static var chatGPTStatus: IOSChatGPTPlanStatus? = nil
}

nonisolated enum IOSModelSetupSection: Int {
    case service, local, host

    // Display order differs from the existing deep link and accessibility IDs.
    static let displayOrder: [Self] = [.host, .service, .local]
    @MainActor var title: String {
        switch self {
        case .host: mLoc("model.center.host_models", "Computer")
        case .service: String(localized: "navigation.providers")
        case .local: mLoc("model.center.local_models", "Local models")
        }
    }
}

private nonisolated struct IOSProviderRows: Sendable {
    var providers: [IOSManualModelProvider]
    var routes: [String: (providerID: String, revision: Int64)] = [:]
    /// Which connection a model belongs to and what Core calls it there.
    var switches: [String: (connection: String, model: String)] = [:]
    var off: Set<String> = []

    init(service: IOSModelConnectionService, profiles: [IOSCanonicalModelProfile]) throws {
        providers = try service.manualProviders()
        let ids = Set(providers.map(\.id))
        for profile in profiles where profile.deletedAtMs == nil && profile.runtime == "remote" {
            guard let source = try? JSONSerialization.jsonObject(with: Data(profile.sourceJSON.utf8)) as? [String: Any],
                  let id = source["connectionID"] as? String else { continue }
            switches[profile.id] = (id, profile.modelName)
            if !profile.enabled { off.insert(profile.id) }
            if ids.contains(id) { routes[profile.id] = (id, profile.revision) }
        }
    }
}

extension View {
    // The containing ModelsView owns the entire navigation bar when hosted
    // in the Connections tab or inside the chat's configuration sheet.
    @ViewBuilder
    func standaloneModelTitle(_ title: String, embedded: Bool) -> some View {
        if embedded { self }
        else { navigationTitle(title) }
    }
}

struct ModelsView: View {
    @Environment(\.dismiss) private var dismiss
    @State private var sourceTab: IOSModelSetupSection
    private let isRootTab: Bool
    @Binding private var requestedSection: IOSModelSetupSection?
    @State private var pendingSource: IOSModelSetupSection?
    var ownsNavigationStack = true
    var onConfigured: ((ModelInfo) -> Void)? = nil
    @EnvironmentObject var container: ServiceContainer
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme

    @State private var apiDraft = IOSModelSetupDraft()
    @State private var addingProvider = false
    @State private var providerRows: IOSProviderRows?
    @State private var switches = AppleModelSwitches()
    @State private var editingProvider: IOSManualModelProvider?
    @State private var loadFailed = false
    @State private var hostHasDraft = false
    @State private var hostVerificationTask: Task<Void, Never>?
    private var hostIsConnecting: Bool { hostVerificationTask != nil }
    @State private var confirmsDiscard = false
    private var hasDraft: Bool { apiDraft.hasChanges || hostHasDraft }
    @State private var models: [ModelInfo]
    @State private var selectedModel: ModelInfo?
    @State private var modelsReloadGeneration = 0
    @State private var detailTarget: ModelInfo? = nil
    @State private var parameterTarget: ModelInfo? = nil
    private struct ProtocolTarget: Identifiable {
        let model: ModelInfo
        let refreshOnOpen: Bool
        var id: String { model.id }
    }
    @State private var protocolTarget: ProtocolTarget?
    @State private var capabilityTarget: ModelInfo? = nil
    @State private var modelTestTarget: ModelInfo? = nil
    @State private var deleteTarget: ModelInfo? = nil
    @State private var showsConfiguredModels = true
    @State private var localRuntime = MLXService.shared
    @State private var runtimeError: String?
    @State private var runtimeErrorTitle: String?
    @State private var statusMessage: String?
    @State private var hostWarning: String?
    @State private var hostAgentSettings: WebAgentProvider.HostAgentSettings?
    @State private var hostPairingRevision = 0
    @State private var hostSheetInitialTab: IOSHostWorkspacePickerSheet.Tab? = nil

    init(ownsNavigationStack: Bool = true, initialSection: IOSModelSetupSection = .service,
         isRootTab: Bool = false, requestedSection: Binding<IOSModelSetupSection?> = .constant(nil),
         onConfigured: ((ModelInfo) -> Void)? = nil) {
        self.isRootTab = isRootTab
        _requestedSection = requestedSection
        _sourceTab = State(initialValue: initialSection)
        self.ownsNavigationStack = ownsNavigationStack; self.onConfigured = onConfigured
        _models = State(initialValue: IOSModelsViewCache.models)
        _selectedModel = State(initialValue: IOSModelsViewCache.selectedModel)
        _hostAgentSettings = State(initialValue: IOSModelsViewCache.hostAgentSettings)
    }

    private func sortedModels(_ predicate: (ModelInfo) -> Bool) -> [ModelInfo] {
        models.filter(predicate).sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }
    private var localModels: [ModelInfo] { sortedModels(\.isLocal) }
    private var cloudModels: [ModelInfo] { sortedModels { !$0.isLocal && !$0.isWebBackend } }
    private var hostModels: [ModelInfo] { sortedModels(\.isWebBackend) }
    private var runningLocalModel: LMModel? { MLXService.availableModels.first { localRuntime.isRunning($0) } }

    var body: some View {
        Group {
            if ownsNavigationStack { NavigationStack { content } }
            else { content }
        }
    }

    private var content: some View {
        VStack(spacing: 0) {
            NolaSlidingTabs(
                items: IOSModelSetupSection.displayOrder, selected: sourceTab,
                title: { $0.title }, identifier: { "model.setup.source.\($0.rawValue)" }, select: changeSource
            )
            .disabled(hostIsConnecting || apiDraft.saving)
            .frame(maxWidth: DesignTokens.pageMaxWidth)
            .padding(.horizontal, horizontalSizeClass == .regular ? DesignTokens.spacing_xl : DesignTokens.spacing_lg)
            .padding(.top, DesignTokens.spacing_sm)
            .padding(.bottom, DesignTokens.spacing_xs)
            if sourceTab == .host, let hostWarning {
                statusBanner(hostWarning, isError: true)
                    .padding(.horizontal, DesignTokens.spacing_lg)
            }
            ZStack(alignment: .top) {
                Group {
                    switch sourceTab {
                    case .service: apiContent
                    case .local:
                        ModelDownloadView(embedded: true) { model in select(model); reloadModels() }.environmentObject(container)
                    case .host:
                        WebHostConfigurationView(
                            existingModel: hostModels.first, embedded: true, presentsPasteControl: true,
                            activeHostSettings: hostAgentSettings,
                            isHostActive: selectedModel?.isWebBackend == true,
                            onActivateHost: {
                                if let model = hostModels.first { select(model) }
                                else if let profile = IOSPairedHostRoster.activeProfile(), let base = profile.baseURLString.isEmpty ? nil : profile.baseURLString {
                                    select(ModelSelectionManager.webBackendModel(baseURL: base, pinnedCertificateSHA256: profile.tlsCertificateSHA256))
                                }
                            },
                            onDraftChanged: { hostHasDraft = $0 }, onVerificationChanged: { hostVerificationTask = $0 },
                            onPairingForgotten: { handlePairingForgotten($0) },
                            onSwitchHost: { handleSwitchHost($0) },
                            onOpenHostSheet: { hostSheetInitialTab = $0 }
                        ) { configured, _ in
                            hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil
                            hostPairingRevision += 1; select(configured); reloadModels()
                        }
                    }
                }
                .id(sourceTab)
                .transition(.asymmetric(
                    insertion: .opacity.combined(with: .scale(scale: 0.988, anchor: .top)),
                    removal: .opacity.animation(.easeOut(duration: DesignTokens.motionFast))
                ))
            }
            .animation(DesignTokens.revealAnimation, value: sourceTab)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .navigationTitle(isRootTab ? "" : sourceTab == .host ? String(localized: "model.web_host.title") : L10n.modelsTitle)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(DesignTokens.backgroundColor, for: .navigationBar).toolbarBackground(.visible, for: .navigationBar)
        .toolbar {
            if isRootTab {
                IOSWorkspaceToolbarHeading(title: String(localized: "navigation.connections"), identifier: "connections.heading")
            }
            if !isRootTab || hostIsConnecting {
                ToolbarItem(placement: isRootTab ? .topBarTrailing : .cancellationAction) {
                    Button {
                        if let hostVerificationTask { hostVerificationTask.cancel() }
                        else if hasDraft { confirmsDiscard = true }
                        else { dismiss() }
                    } label: {
                        if hostIsConnecting { Text(NSLocalizedString("model.web_host.cancel_verification", comment: "")) }
                        else if ownsNavigationStack { Text(L10n.close) }
                        else { Image(systemName: "chevron.backward").accessibilityLabel(L10n.back) }
                    }
                    .disabled(apiDraft.saving)
                    .accessibilityIdentifier(hostIsConnecting ? "model.web_host.cancel_verification" : "model.setup.close")
                }
            }
        }
        .navigationBarBackButtonHidden(!ownsNavigationStack)
        .background { if !ownsNavigationStack { ChatNavigationGestureBridge(isEnabled: !hasDraft && !hostIsConnecting).frame(width: 0, height: 0) } }
        .interactiveDismissDisabled(hasDraft || hostIsConnecting)
        .alert(runtimeErrorTitle ?? mLoc("model.center.runtime_error.title", "Local model could not start"),
               isPresented: Binding(get: { runtimeError != nil }, set: { if !$0 { runtimeError = nil; runtimeErrorTitle = nil } })) {
            Button(L10n.ok, role: .cancel) { runtimeError = nil; runtimeErrorTitle = nil }
        } message: { Text(runtimeError ?? "") }
        .alert(mLoc("model.setup.discard_title", "Discard unsaved changes?"), isPresented: $confirmsDiscard) {
            Button(mLoc("model.setup.discard", "Discard changes"), role: .destructive) {
                if let pendingSource {
                    sourceTab = pendingSource
                    self.pendingSource = nil
                } else { dismiss() }
            }.accessibilityIdentifier("model.setup.discard")
            Button(mLoc("model.setup.keep_editing", "Keep editing"), role: .cancel) { pendingSource = nil }
                .accessibilityIdentifier("model.setup.keep_editing")
        }
        .onChange(of: requestedSection, initial: true) { _, section in
            guard let section else { return }
            requestedSection = nil
            changeSource(to: section)
        }
        .onChange(of: sourceTab) { _, section in
            if section != .host { hostHasDraft = false }
        }
        // These updates belong to the whole Connections page. A section
        // change must not replay the downloader's initial value and reload
        // the provider form while it is appearing.
        .onReceive(container.chatManager.$selectedModelInfo) { selectedModel = $0; IOSModelsViewCache.selectedModel = $0 }
        .onReceive(container.modelDownloader.$downloadedModels.removeDuplicates().dropFirst()) { _ in reloadModels() }
        .task { await reloadModelsAsync() }
        .onCoreChange([.models]) { reloadModels() }
        .task(id: [hostModels.first?.baseURL ?? "", String(hostPairingRevision)]) { await refreshHostAgentSettings() }
        .sheet(item: $hostSheetInitialTab) { initialTab in
            if let model = hostModels.first, let connection = model.pairedHostConnection {
                let rosterProfile = IOSPairedHostRoster.profile(forBaseURL: connection.baseURL.absoluteString)
                let hostName = rosterProfile?.computerName ?? IOSPairedHostProfile.computerName(
                    for: connection.baseURL, reported: hostAgentSettings?.host_identity?.effectiveDisplayName
                )
                IOSHostWorkspacePickerSheet(
                    hostDisplayName: hostName, isHostOnline: hostAgentSettings != nil,
                    baseURL: connection.baseURL, token: connection.token, pinnedCertificateSHA256: model.tlsCertificateSHA256,
                    conversationId: "",
                    currentWorkspaceRoot: hostAgentSettings?.effectiveWorkspaceRoot ?? rosterProfile?.lastWorkspaceRoot,
                    isScratchWorkspace: hostAgentSettings?.is_scratch_workspace ?? false,
                    hostModels: hostAgentSettings?.model_profiles.filter(\.enabled) ?? [],
                    defaultModelProfileID: hostAgentSettings?.defaultModelProfileID, defaultModelID: hostAgentSettings?.defaultModelID,
                    executionBackends: hostAgentSettings?.execution_backends ?? [],
                    initialTab: initialTab
                )
            }
        }
    }

    private func handlePairingForgotten(_ forgottenURL: URL) {
        hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil; hostPairingRevision += 1
        let origin = ModelSelectionManager.normalizedWebHostURL(forgottenURL.absoluteString)
        let matchesTarget: (ModelInfo) -> Bool = { model in
            model.isWebBackend && model.baseURL.map(ModelSelectionManager.normalizedWebHostURL) == origin
        }
        if let current = container.chatManager.selectedModelInfo, matchesTarget(current) {
            clearSelectedModelState(stopLocal: false, clearDefault: false)
        } else if models.contains(where: matchesTarget) {
            container.reconfigureIfPossible(selectedModel: nil)
        }
        reloadModels()
    }

    private func handleSwitchHost(_ profile: IOSPairedHostProfile) {
        let switchedModel = ModelSelectionManager.webBackendModel(baseURL: profile.baseURLString, pinnedCertificateSHA256: profile.tlsCertificateSHA256)
        hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil; hostPairingRevision += 1
        select(switchedModel); reloadModels()
    }

    private func clearSelectedModelState(stopLocal: Bool, clearDefault: Bool = true) {
        if stopLocal { MLXService.shared.stop(); container.useLocalModel = false }
        container.chatManager.selectedModelInfo = nil; container.configurationModel = nil
        if clearDefault { ModelSelectionManager.clearSelectedModel() }
        selectedModel = nil; IOSModelsViewCache.selectedModel = nil
        container.reconfigureIfPossible(selectedModel: nil)
    }

    private func changeSource(to section: IOSModelSetupSection) {
        guard !hostIsConnecting, !apiDraft.saving, sourceTab != section else { return }
        if sourceTab == .host && hostHasDraft {
            pendingSource = section
            confirmsDiscard = true
        } else {
            sourceTab = section
        }
    }

    private var providerForm: some View {
        IOSModelSetupForm(service: IOSModelConnectionService(application: container.applicationRuntime), draft: $apiDraft) { model in
            addingProvider = false
            showsConfiguredModels = true
            statusMessage = mLoc("model.setup.saved", "Saved and set as default · not tested")
            applyCommittedModel(model, reload: true)
        }
    }

    private var apiContent: some View {
        NolaPage {
            savedProviders
            if let statusMessage, !statusMessage.isEmpty { statusBanner(statusMessage) }
            providerChoices
            let providerModelsEmpty = localModels.isEmpty && cloudModels.isEmpty
            if !providerModelsEmpty {
                DisclosureGroup(isExpanded: $showsConfiguredModels) {
                    let local = localModels
                    let cloud = cloudModels
                    let grouped = !local.isEmpty && !cloud.isEmpty
                    modelListSection(title: grouped ? mLoc("model.center.local_models", "Local models") : nil, items: local)
                    modelListSection(title: grouped ? mLoc("model.center.cloud_models", "Cloud models") : nil, items: cloud)
                } label: {
                    Text(mLoc("model.setup.configured", "Configured models")).font(.headline).frame(minHeight: 44)
                }
                .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                .padding(.horizontal, DesignTokens.spacing_lg)
                .padding(.vertical, DesignTokens.spacing_xs)
                .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
            }
        }
        .scrollDismissesKeyboard(.immediately)
        .modelSwitchNotice(switches)
        .sheet(item: $editingProvider) { provider in
            NavigationStack {
                IOSManualProviderEditor(provider: provider, service: IOSModelConnectionService(application: container.applicationRuntime)) { deleted in
                    let affected = providerRows?.routes.compactMap { $0.value.providerID == provider.id ? $0.key : nil } ?? []
                    providerChanged(affected: Set(affected), deleted: deleted)
                }
            }
        }
        .sheet(item: $parameterTarget) { model in NavigationStack { ModelParametersView(modelID: model.id, displayName: model.name, isLocal: model.isLocal) } }
        .sheet(item: $protocolTarget) { target in
            NavigationStack {
                IOSModelProtocolEditor(model: target.model, service: IOSModelConnectionService(application: container.applicationRuntime), refreshOnOpen: target.refreshOnOpen) { configured in
                    applyCommittedModel(configured, reload: true)
                }
            }
        }
        .sheet(item: $capabilityTarget) { model in
            NavigationStack {
                IOSModelExecutionCapabilitiesView(model: model) { capabilities in
                    let updated = try ModelSelectionManager.updateExecutionCapabilities(for: model, to: capabilities)
                    if isSelected(model) { updateActiveModel(updated) }
                    reloadModels()
                }
            }
        }
        .sheet(item: $modelTestTarget) { model in NavigationStack { IOSModelInferenceTestView(model: model).environmentObject(container) } }
        .confirmationDialog(mLoc("model.delete.title", "Delete Model?"), isPresented: optionalPresented($deleteTarget), titleVisibility: .visible) {
            Button(L10n.modelDeleteConfirm, role: .destructive) { if let target = deleteTarget { deleteConfiguredModel(target) }; deleteTarget = nil }
            Button(L10n.cancel, role: .cancel) { deleteTarget = nil }
        } message: { if let target = deleteTarget { Text(target.name) } }
    }

    /// Keep the two ways to connect in place as the catalog loads. The form's
    /// draft belongs to ModelsView so folding it never throws away typed data.
    private var providerChoices: some View {
        VStack(spacing: DesignTokens.spacing_md) {
            VStack(alignment: .leading, spacing: DesignTokens.spacing_md) {
                HStack(alignment: .top, spacing: DesignTokens.spacing_md) {
                    ZStack {
                        RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                            .fill(DesignTokens.primaryColor.opacity(colorScheme == .dark ? 0.22 : 0.12))
                        Image(systemName: "key.fill")
                            .font(.system(size: 17, weight: .semibold))
                            .foregroundStyle(DesignTokens.primaryColor)
                    }
                    .frame(width: 40, height: 40)
                    .accessibilityHidden(true)

                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 8) {
                            Text(String(localized: "model.connections.api_title"))
                                .font(.headline)
                                .foregroundStyle(DesignTokens.contentColor)
                            if apiDraft.hasChanges, !addingProvider {
                                Text("chat.history.draft")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(DesignTokens.warningColor)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 2)
                                    .background(DesignTokens.warningColor.opacity(0.14), in: Capsule())
                            }
                        }
                        Text(String(localized: "model.connections.api_detail"))
                            .font(.subheadline)
                            .foregroundStyle(DesignTokens.contentColor)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }

                if !addingProvider {
                    Text(String(localized: "model.connections.api_steps_hint"))
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(DesignTokens.contentColor)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 9)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous))
                }

                Button {
                    withAnimation(DesignTokens.disclosureAnimation) {
                        addingProvider.toggle()
                        if addingProvider { statusMessage = nil }
                    }
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: addingProvider ? "chevron.up" : "plus.circle.fill")
                            .font(.subheadline.weight(.semibold))
                        Text(addingProvider
                             ? String(localized: "model.connections.api_hide")
                             : String(localized: "model.connections.api_cta"))
                            .font(.subheadline.weight(.semibold))
                    }
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                .disabled(apiDraft.saving)
                .accessibilityIdentifier("model.connection.add")
                .accessibilityValue(addingProvider ? Text("Expanded") : Text("Collapsed"))

                if addingProvider {
                    Divider()
                    providerForm.nolaDisclosureTransition()
                }
            }
            .padding(DesignTokens.spacing_lg)
            .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
            .overlay(
                RoundedRectangle(cornerRadius: DesignTokens.radius_card)
                    .strokeBorder(DesignTokens.primaryColor.opacity(colorScheme == .dark ? 0.34 : 0.22), lineWidth: 1)
            )

            IOSChatGPTAccountCard(
                runtime: container.applicationRuntime,
                selectedModelID: selectedModel?.id,
                onSelectModel: { model in
                    select(model)
                    reloadModels()
                },
                onDisconnected: {
                    if selectedModel?.id.hasPrefix("chatgpt-plan:") == true {
                        clearSelectedModelState(stopLocal: false, clearDefault: false)
                    }
                    reloadModels()
                }
            )
            .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
        }
    }

    @ViewBuilder private var savedProviders: some View {
        if loadFailed {
            HStack {
                Text("model.connections.read_failed")
                    .accessibilityIdentifier("model.connection.readError")
                Spacer()
                Button("common.retry") { reloadModels() }.frame(minHeight: 44)
            }
        }
        if let providers = providerRows?.providers, !providers.isEmpty {
            VStack(spacing: 0) {
                ForEach(providers) { provider in
                    HStack(spacing: 12) {
                    Button { editingProvider = provider } label: {
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(verbatim: provider.connection.display_name)
                                    .font(.headline).lineLimit(2).truncationMode(.middle)
                                if let host = URL(string: provider.connection.base_url)?.host {
                                    Text(verbatim: host).font(.subheadline)
                                        .foregroundStyle(DesignTokens.secondaryContentColor)
                                        .lineLimit(1).truncationMode(.middle)
                                }
                            }
                            Spacer(minLength: 4)
                            Label("common.edit", systemImage: "pencil")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                        }
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightCompact, alignment: .leading)
                        .padding(.vertical, DesignTokens.spacing_md)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.nolaTactileControl)
                    .accessibilityIdentifier("model.connection.edit." + provider.id)
                    modelSwitch(provider.id, saved: provider.connection.enabled, label: AppleModelChoiceText(.current)("useConnection"))
                        .accessibilityIdentifier("model.connection.switch." + provider.id)
                    }
                    if !isConnected(provider.id) {
                        Text(verbatim: AppleModelChoiceText(.current)("connectionOff")).font(.footnote)
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .frame(maxWidth: .infinity, alignment: .leading).padding(.bottom, DesignTokens.spacing_md)
                    }
                    if provider.id != providers.last?.id { Divider() }
                }
            }
            .padding(.horizontal, DesignTokens.spacing_lg)
            .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
        }
    }

    @MainActor
    private func refreshHostAgentSettings() async {
        hostWarning = nil
        guard let model = hostModels.first, let connection = model.pairedHostConnection else {
            hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil; return
        }
        let start = CFAbsoluteTimeGetCurrent()
        let transport = IOSPairedHostRoster.transportLabel(for: connection.baseURL)
        do {
            let settings = try await WebAgentProvider.fetchHostAgentSettings(baseURL: connection.baseURL, token: connection.token, pinnedCertificateSHA256: model.tlsCertificateSHA256)
            let elapsedMs = max(1, Int(((CFAbsoluteTimeGetCurrent() - start) * 1000.0).rounded()))
            guard !Task.isCancelled else { return }
            guard settings.host_identity?.id == connection.hostID else {
                hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil
                hostWarning = mLoc("model.host.identity_changed", "The connected host identity changed. Forget the existing pairing before reconnecting.")
                return
            }
            hostAgentSettings = settings; IOSModelsViewCache.hostAgentSettings = settings
            IOSPairedHostRoster.updateMetadata(hostID: connection.hostID, baseURLString: connection.baseURL.absoluteString,
                hostDisplayName: settings.host_identity?.effectiveDisplayName, workspaceRoot: settings.effectiveWorkspaceRoot,
                modelNames: settings.model_profiles.filter(\.enabled).map(\.displayName), latencyMs: elapsedMs, isReachable: true, transport: transport)
        } catch {
            guard !Task.isCancelled else { return }
            hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil
            IOSPairedHostRoster.updateMetadata(hostID: connection.hostID, baseURLString: connection.baseURL.absoluteString, isReachable: false, transport: transport)
        }
    }

    private func modelListSection(title: String?, items: [ModelInfo]) -> some View {
        Group {
            if !items.isEmpty {
                VStack(alignment: .leading, spacing: DesignTokens.spacing_sm) {
                    if let title { NolaSectionTitle(icon: "list.bullet.rectangle", title: title) }
                    VStack(spacing: 0) {
                        ForEach(items) { model in
                            modelRow(model)
                            if model.id != items.last?.id || model.isLocal != items.last?.isLocal { NolaDivider(leading: 24) }
                        }
                    }
                }
            }
        }
    }

    /// Without a model the whole connection is meant. A press counts at once.
    private func modelSwitch(_ connection: String, _ model: String? = nil, saved: Bool, label: String) -> some View {
        Toggle(isOn: Binding(get: { switches.shows(connection, model: model, saved: saved) }, set: { on in
            switches.press(.init(connection_id: connection, model_ids: model.map { [$0] }, enabled: on),
                           using: IOSModelConnectionService(application: container.applicationRuntime)) { change in
                // Show what was saved until the list is read again.
                if let names = change.model_ids {
                    for (id, route) in providerRows?.switches ?? [:] where route.connection == connection && names.contains(route.model) {
                        if change.enabled { providerRows?.off.remove(id) } else { providerRows?.off.insert(id) }
                    }
                } else if let index = providerRows?.providers.firstIndex(where: { $0.id == connection }) {
                    providerRows?.providers[index].connection.enabled = change.enabled
                }
                reloadModels()
            } failed: {
                runtimeErrorTitle = mLoc("model.center.selection_error.title", "Could not select model")
                runtimeError = $0.localizedDescription
            }
        })) { Text(verbatim: label) }
            .labelsHidden().tint(DesignTokens.actionColor)
    }

    private func isOff(_ model: ModelInfo) -> Bool {
        guard let rows = providerRows, let route = rows.switches[model.id] else { return false }
        return !switches.shows(route.connection, model: route.model, saved: !rows.off.contains(model.id))
    }

    private func isConnected(_ connection: String) -> Bool {
        switches.shows(connection, saved: providerRows?.providers.first { $0.id == connection }?.connection.enabled ?? true)
    }

    private func modelRow(_ model: ModelInfo) -> some View {
        HStack(alignment: .top, spacing: 8) {
            modelDisclosure(model)
            if let route = providerRows?.switches[model.id] {
                modelSwitch(route.connection, route.model, saved: providerRows?.off.contains(model.id) != true, label: model.name)
                    .disabled(!isConnected(route.connection)).frame(minHeight: 54)
                    .accessibilityIdentifier("model.switch.\(model.id)")
            }
        }
    }

    private func modelDisclosure(_ model: ModelInfo) -> some View {
        DisclosureGroup(isExpanded: Binding(get: { detailTarget?.id == model.id }, set: { detailTarget = $0 ? model : nil })) {
            modelDetailContent(model)
        } label: {
            let monogram = model.name.trimmingCharacters(in: .whitespacesAndNewlines).first?.uppercased() ?? "M"
            HStack(spacing: 12) {
                Text(verbatim: monogram)
                    .font(.system(size: 14, weight: .bold, design: .rounded))
                    .foregroundStyle(isSelected(model) ? DesignTokens.onActionColor : DesignTokens.secondaryContentColor)
                    .frame(width: 34, height: 34)
                    .background(isSelected(model) ? DesignTokens.actionColor : DesignTokens.rowFillColor,
                                in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous))
                VStack(alignment: .leading, spacing: 3) {
                    Text(model.name).font(.body.weight(isSelected(model) ? .semibold : .medium))
                        .foregroundStyle(isOff(model) ? DesignTokens.secondaryContentColor : DesignTokens.contentColor).lineLimit(1)
                    Text(modelDetail(model)).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor)
                        .lineLimit(1).truncationMode(.middle)
                }
                Spacer(minLength: 8)
                if isSelected(model) { Image(systemName: "checkmark.circle.fill").font(.system(size: 18, weight: .semibold)).foregroundStyle(DesignTokens.actionColor) }
            }
            .frame(maxWidth: .infinity, minHeight: 54, alignment: .leading).contentShape(Rectangle())
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true)).buttonStyle(.plain)
        .accessibilityIdentifier("model.row.\(model.id)")
    }

    private func modelDetailContent(_ model: ModelInfo) -> some View {
        VStack(alignment: .leading, spacing: DesignTokens.spacing_sm) {
            HStack(spacing: 6) {
                if model.isLocal {
                    Image(systemName: "arrow.down.circle.fill"); Text(mLoc("model.center.downloaded", "Downloaded"))
                }
                if model.isLocal, let runtimeModel = resolveLocalModel(model) {
                    if localRuntime.isRunning(runtimeModel) {
                        Image(systemName: "bolt.fill").foregroundStyle(DesignTokens.successColor); Text(mLoc("model.center.running", "Running"))
                    } else if localRuntime.loadingModelName == runtimeModel.name {
                        ProgressView().controlSize(.small); Text(mLoc("model.center.starting", "Starting"))
                    }
                }
            }
            .font(.caption2.weight(.medium)).foregroundStyle(.secondary).padding(.leading, 28)

            HStack(spacing: 10) {
                if isSelected(model) {
                    Label(mLoc("model.center.active", "Active"), systemImage: "checkmark.circle.fill")
                        .font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.actionColor)
                        .padding(.horizontal, 14).padding(.vertical, 8).background(DesignTokens.accentSubtleColor, in: Capsule())
                } else if !isOff(model) {
                    Button { select(model) } label: {
                        Text(mLoc("model.center.use", "Use")).font(.subheadline.weight(.semibold)).padding(.horizontal, 16).padding(.vertical, 8)
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill))
                    .accessibilityIdentifier("model.use." + model.id)
                }

                if model.isLocal, let runtimeModel = resolveLocalModel(model) {
                    if localRuntime.isRunning(runtimeModel) {
                        Button { localRuntime.stop() } label: {
                            Label(mLoc("model.center.stop", "Stop"), systemImage: "stop.fill").font(.caption.weight(.semibold)).padding(.horizontal, 12).frame(minHeight: 36)
                        }
                        .buttonStyle(NolaSecondaryButtonStyle()).tint(.secondary)
                    } else if localRuntime.loadingModelName != runtimeModel.name && isSelected(model) {
                        Button { startLocalModel(runtimeModel) } label: {
                            Label(mLoc("model.center.start", "Start"), systemImage: "play.fill").font(.caption.weight(.semibold)).padding(.horizontal, 12).frame(minHeight: 36)
                        }
                        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill)).disabled(runningLocalModel != nil)
                    }
                }

                if model.isWebBackend {
                    Button { sourceTab = .host } label: {
                        Label(mLoc("model.center.configure_host", "Configure host"), systemImage: "checkmark.shield")
                            .font(.caption.weight(.semibold)).padding(.horizontal, 12).frame(minHeight: 36)
                    }
                    .buttonStyle(NolaSecondaryButtonStyle()).accessibilityLabel(mLoc("model.center.configure_host", "Configure host"))
                }

                Spacer(minLength: 8)

                if !model.isWebBackend {
                    Menu {
                        Button { modelTestTarget = model } label: { Label(mLoc("model.test.title", "Test model"), systemImage: "gauge.with.dots.needle.67percent") }
                        Button { parameterTarget = model } label: { Label(mLoc("model.center.parameters", "Parameters"), systemImage: "slider.horizontal.3") }
                            .accessibilityIdentifier("model.parameters.\(model.id)")
                        if !model.isLocal, providerRows?.routes[model.id] != nil {
                            Button { capabilityTarget = model } label: { Label(mLoc("model.center.execution_capabilities", "Capabilities"), systemImage: "checkmark.shield") }
                                .accessibilityIdentifier("model.capabilities.\(model.id)")
                            if [.chatCompletions, .responses, .anthropic, .gemini].contains(model.wireProtocol) {
                                Button { protocolTarget = ProtocolTarget(model: model, refreshOnOpen: true) } label: { Label(NSLocalizedString("model.chatgpt.refresh", comment: ""), systemImage: "arrow.clockwise") }
                                    .accessibilityIdentifier("model.refresh.\(model.id)")
                                Button { protocolTarget = ProtocolTarget(model: model, refreshOnOpen: false) } label: { Label(NSLocalizedString("model.connections.protocol", comment: "Protocol"), systemImage: "arrow.triangle.branch") }
                                    .accessibilityIdentifier("model.protocol.\(model.id)")
                            }
                            Divider()
                            Button(role: .destructive) { deleteTarget = model } label: { Label(L10n.commonDelete, systemImage: "trash") }
                                .accessibilityIdentifier("model.delete.\(model.id)")
                        }
                    } label: {
                        Image(systemName: "ellipsis.circle").font(.title3).foregroundStyle(DesignTokens.secondaryContentColor).frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).accessibilityLabel(mLoc("model.center.more_actions", "Model actions")).accessibilityIdentifier("model.actions.\(model.id)")
                }
            }
            .padding(.leading, 28)

            if model.isLocal, let runtimeModel = resolveLocalModel(model),
               !localRuntime.isRunning(runtimeModel), localRuntime.loadingModelName != runtimeModel.name,
               isSelected(model), runningLocalModel != nil {
                Text(mLoc("model.center.start_blocked_hint", "Stop the running local model before starting this one."))
                    .font(.caption).foregroundStyle(.secondary).padding(.leading, 28)
            }
        }
        .padding(.vertical, DesignTokens.spacing_sm).accessibilityElement(children: .contain)
    }

    private func statusBanner(_ message: String, isError: Bool = false) -> some View {
        let tint: Color = isError ? DesignTokens.dangerColor : DesignTokens.successColor
        return HStack(alignment: .top, spacing: DesignTokens.spacing_sm) {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill").foregroundStyle(tint)
            Text(message).font(.footnote).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button { if isError { hostWarning = nil } else { statusMessage = nil } } label: { Image(systemName: "xmark").frame(width: 44, height: 44) }
                .buttonStyle(.plain).foregroundStyle(.secondary).accessibilityLabel(mLoc("common.close", "Close"))
        }
        .padding(DesignTokens.spacing_md)
        .background(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).fill(tint.opacity(DesignTokens.overlaySoftOpacity)))
        .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(tint.opacity(0.22), lineWidth: 1))
    }

    private func deleteConfiguredModel(_ model: ModelInfo) {
        guard let route = providerRows?.routes[model.id] else { return }
        let service = IOSModelConnectionService(application: container.applicationRuntime)
        Task {
            do {
                try await Task.detached(priority: .userInitiated) {
                    guard try service.manualProviders().contains(where: { $0.id == route.providerID }) else {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
                    let deleted: Bool = try service.command([
                        "type": .string("delete_profile"), "id": .string(model.id),
                        "expected_revision": .signedInteger(route.revision)
                    ])
                    guard deleted else { throw IOSApplicationRuntimeError.invalidResponse }
                }.value
                providerChanged(affected: [model.id], deleted: true)
            } catch {
                runtimeErrorTitle = String(localized: "model.delete.title")
                runtimeError = String(localized: "model.connections.changed")
                reloadModels()
            }
        }
    }

    private func providerChanged(affected: Set<String>, deleted: Bool) {
        statusMessage = nil
        if deleted {
            detailTarget = nil
            if let selectedModel, affected.contains(selectedModel.id) {
                clearSelectedModelState(stopLocal: false, clearDefault: false)
            }
        }
        Task {
            await reloadModelsAsync()
            if !deleted, let current = selectedModel, affected.contains(current.id),
               let updated = models.first(where: { $0.id == current.id }) {
                updateActiveModel(updated)
            }
        }
    }

    private func reloadModels() { Task { await reloadModelsAsync() } }

    @MainActor
    private func reloadModelsAsync() async {
        modelsReloadGeneration += 1
        let generation = modelsReloadGeneration
        let service = IOSModelConnectionService(application: container.applicationRuntime)
        do {
            let loaded = try await Task.detached(priority: .userInitiated) {
                let profiles = try service.application.listModelProfilesWithOff()
                let selected = Result { try ModelSelectionManager.lastSelectedModel(using: service.application) }
                return (profiles.compactMap { $0.runtime == "remote" ? ModelSelectionManager.storedModelInfo(from: $0) : ModelSelectionManager.modelInfo(from: $0) },
                        selected, try? IOSProviderRows(service: service, profiles: profiles))
            }.value
            guard !Task.isCancelled, generation == modelsReloadGeneration else { return }
            models = loaded.0
            providerRows = loaded.2
            loadFailed = loaded.2 == nil
            let saved: ModelInfo?
            switch loaded.1 {
            case .success(let model): saved = model
            case .failure: saved = nil; loadFailed = true
            }
            let resolvedSelected = container.chatManager.getCurrentModel() ?? saved
            selectedModel = resolvedSelected
            IOSModelsViewCache.models = loaded.0; IOSModelsViewCache.selectedModel = resolvedSelected
        } catch {
            guard !Task.isCancelled, generation == modelsReloadGeneration else { return }
            loadFailed = true
            providerRows = nil
        }
    }

    private func resolveLocalModel(_ model: ModelInfo) -> LMModel? {
        if let type = ModelDownloader.ModelType(rawValue: model.id), let mlxName = type.mlxModelName,
           let resolved = MLXService.availableModels.first(where: { $0.name == mlxName }) { return resolved }
        return MLXService.availableModels.first { $0.id == model.id || $0.name == model.id }
    }

    private func startLocalModel(_ model: LMModel) {
        Task {
            do { try await localRuntime.start(model: model) }
            catch {
                runtimeErrorTitle = mLoc("model.center.runtime_error.title", "Local model could not start")
                runtimeError = error.localizedDescription
            }
        }
    }

    private func updateActiveModel(_ model: ModelInfo) {
        container.chatManager.selectModel(model, persistAsDefault: false)
        selectedModel = model
        IOSModelsViewCache.selectedModel = model
    }

    /// Core has committed the default. Only update the open views and their owner.
    private func applyCommittedModel(_ model: ModelInfo, reload: Bool = false) {
        updateActiveModel(model)
        if !model.isLocal && !model.isWebBackend { detailTarget = nil }
        if reload { reloadModels() }
        onConfigured?(model)
    }

    private func select(_ model: ModelInfo) {
        if model.isWebBackend, (model.baseURL?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != false || model.resolvedAPIKey?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != false) {
            sourceTab = .host; return
        }
        do { try ModelSelectionManager.commitSelectedModel(model, using: container.applicationRuntime) }
        catch {
            runtimeErrorTitle = mLoc("model.center.selection_error.title", "Could not select model")
            runtimeError = error.localizedDescription; return
        }
        applyCommittedModel(model)
        guard sourceTab == .service else { statusMessage = nil; return }
        statusMessage = model.isLocal
            ? mFmt("model.center.local_selected_format", "%@ selected. Start it when you are ready to run locally.", model.name)
            : mFmt("model.center.remote_selected_format", "%@ is now active.", model.name)
    }

    private func isSelected(_ model: ModelInfo) -> Bool { selectedModel?.id == model.id && selectedModel?.isLocal == model.isLocal }
    private func modelDetail(_ model: ModelInfo) -> String {
        if let baseURL = model.baseURL, let host = URL(string: baseURL)?.host, !host.isEmpty { return host }
        return model.source
    }
}

private struct IOSModelExecutionCapabilitiesView: View {
    @Environment(\.dismiss) private var dismiss
    let model: ModelInfo
    let onSave: (ModelExecutionCapabilities) throws -> Void
    @State private var capabilities: ModelExecutionCapabilities
    @State private var errorMessage: String?
    @State private var showDiscardConfirmation = false
    private var isDirty: Bool { capabilities != (model.executionCapabilities ?? .init(toolCalls: true)) }

    init(model: ModelInfo, onSave: @escaping (ModelExecutionCapabilities) throws -> Void) {
        self.model = model; self.onSave = onSave
        _capabilities = State(initialValue: model.executionCapabilities ?? .init(toolCalls: true))
    }

    var body: some View {
        Form {
            Group {
                Section {
                    Text(mLoc("model.execution.hint", "Tool calls are enabled by default on import. Provider declarations and your explicit settings override this default.")).font(.footnote).foregroundStyle(.secondary)
                    Toggle(mLoc("model.execution.tools", "Native tool calls"), isOn: $capabilities.toolCalls)
                    Toggle(mLoc("model.execution.images", "Image input"), isOn: $capabilities.imageInput)
                    Toggle(mLoc("model.execution.image_generation", "Image generation"), isOn: $capabilities.imageGeneration)
                    Toggle(mLoc("model.execution.video_generation", "Video generation"), isOn: $capabilities.videoGeneration)
                    Toggle(mLoc("model.execution.reasoning", "Reasoning summaries"), isOn: $capabilities.reasoning)
                    Toggle(mLoc("model.execution.sampling", "Temperature and Top P"), isOn: $capabilities.samplingParameters)
                    Picker(mLoc("model.execution.output_field", "Chat output limit field"), selection: Binding(get: { capabilities.chatOutputTokenField ?? .auto }, set: { capabilities.chatOutputTokenField = $0 })) {
                        Text(mLoc("model.execution.output_auto", "Automatic")).tag(ChatOutputTokenField.auto)
                        Text(mLoc("model.execution.output_standard", "Standard limit")).tag(ChatOutputTokenField.maxTokens)
                        Text(mLoc("model.execution.output_completion", "Completion limit (newer models)")).tag(ChatOutputTokenField.maxCompletionTokens)
                    }
                }
                if let errorMessage { Text(errorMessage).foregroundStyle(DesignTokens.dangerColor) }
            }
            .listRowBackground(DesignTokens.surfaceColor).listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface().navigationTitle(model.name).navigationBarTitleDisplayMode(.inline).interactiveDismissDisabled(isDirty)
        .confirmationDialog(mLoc("common.discard_changes", "Discard Changes?"), isPresented: $showDiscardConfirmation) {
            Button(mLoc("common.discard", "Discard"), role: .destructive) { dismiss() }
            Button(L10n.cancel, role: .cancel) {}
        }
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button(L10n.cancel) { if isDirty { showDiscardConfirmation = true } else { dismiss() } } }
            ToolbarItem(placement: .confirmationAction) {
                Button(L10n.commonSave) { do { try onSave(capabilities); dismiss() } catch { errorMessage = error.localizedDescription } }.disabled(!isDirty)
            }
        }
    }
}


/// Saved pairing credentials belong to the approved endpoint, never an edited destination.
nonisolated enum IOSHostConnectionDraftPolicy {
    static func endpoint(_ raw: String) -> URL? { AppleHostConnectionSetup.endpoint(raw) }

    static func canReuseSavedToken(for url: URL, original: String?) -> Bool {
        guard let original, let approved = endpoint(original) else { return false }
        return AppleHostConnectionSetup.sameEndpoint(url, approved)
    }

    static func token(entered: String, for url: URL, original: String?, loadSaved: () -> String?) -> String {
        let entered = entered.trimmingCharacters(in: .whitespacesAndNewlines)
        if !entered.isEmpty { return entered }
        guard canReuseSavedToken(for: url, original: original) else { return "" }
        return loadSaved()?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    }
}

/// Reusable paired-host status summary row shared between Connections and Chat Settings.
struct IOSPairedHostSummaryRow: View {
    let displayName: String
    let transportTitle: String
    let verified: Bool
    let verifiedLabel: String
    let unverifiedLabel: String

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Image(systemName: verified ? "desktopcomputer.and.macbook" : "exclamationmark.triangle")
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(verified ? DesignTokens.successColor : DesignTokens.warningColor)
                .frame(width: 38, height: 38)
                .background(
                    (verified ? DesignTokens.successColor : DesignTokens.warningColor).opacity(0.10),
                    in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                )
            VStack(alignment: .leading, spacing: 3) {
                Text(displayName).font(.subheadline.weight(.semibold)).lineLimit(1)
                Text(transportTitle).font(.caption).foregroundStyle(.secondary)
            }
            Spacer(minLength: 6)
            Label(
                verified ? verifiedLabel : unverifiedLabel,
                systemImage: verified ? "checkmark.shield.fill" : "exclamationmark.shield"
            )
            .font(.caption.weight(.semibold))
            .foregroundStyle(verified ? DesignTokens.successColor : DesignTokens.warningColor)
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
    }
}

struct WebHostConfigurationView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var colorScheme

    @State private var hostActionError: String?

    let existingModel: ModelInfo?
    let embedded: Bool
    let presentsPasteControl: Bool
    let activeHostSettings: WebAgentProvider.HostAgentSettings?
    let isHostActive: Bool
    let onActivateHost: (() -> Void)?
    let onDraftChanged: (Bool) -> Void
    let onVerificationChanged: (Task<Void, Never>?) -> Void
    let onPairingForgotten: (URL) -> Void
    let onSwitchHost: ((IOSPairedHostProfile) -> Void)?
    let onOpenHostSheet: ((IOSHostWorkspacePickerSheet.Tab) -> Void)?
    let onConnected: (ModelInfo, String) -> Void

    @StateObject private var lanBrowser = AppleLanHostBrowser()
    @State private var showLanDiscovery = false
    @State private var showingPairingMethods = false
    @State private var savedHostURLBeforeAdd: String?
    @State private var manualExpanded = false
    @State private var hostURL: String
    @State private var hasEditedHostURL = false
    @State private var accessToken: String
    @State private var verificationID: UUID?
    private var isConnecting: Bool { verificationID != nil }
    @State private var verifiedAddress: String?
    @State private var pairingToForget: IOSHostPairingTarget?
    @State private var pasteboardReady = false
    @State private var pasteboardConnection: Task<Void, Never>?
    @State private var importedSetup: AppleHostConnectionSetup?
    @State private var pendingInvitation: IOSMobilePairingLink?
    @State private var rosterProfiles: [IOSPairedHostProfile] = IOSPairedHostRoster.loadProfiles()
    @State private var activeRosterHostID: String? = IOSPairedHostRoster.activeHostID()
    @State private var conversationHost: IOSHostPairingTarget?
    @State private var renameTarget: IOSPairedHostProfile?
    @State private var renameDraft: String = ""
    @State private var removeTarget: IOSPairedHostProfile?
    private enum ConnectionField: Hashable {
        case url
        case token
    }
    private enum ConnectionRow: Hashable {
        case setup
        case active
        case computers
    }
    // A UIKit address field owns its first responder. SwiftUI only tracks the
    // SecureField, otherwise clearing an error can resign the address mid-input.
    @State private var addressFocused = false
    @FocusState private var tokenFocused: Bool

    private func focusConnectionField(_ field: ConnectionField?) {
        addressFocused = field == .url
        tokenFocused = field == .token
    }

    private var hasDraft: Bool {
        pendingInvitation != nil
            || (hasEditedHostURL && hostURL != (savedHostURLBeforeAdd ?? existingModel?.baseURL ?? ""))
            || !accessToken.isEmpty
    }
    @State private var confirmsDiscard = false
    @State private var connectionTask: Task<Void, Never>?
    @State private var errorMessage: String?

    init(
        existingModel: ModelInfo?, embedded: Bool = false, presentsPasteControl: Bool = true,
        activeHostSettings: WebAgentProvider.HostAgentSettings? = nil,
        isHostActive: Bool = false,
        onActivateHost: (() -> Void)? = nil,
        onDraftChanged: @escaping (Bool) -> Void = { _ in },
        onVerificationChanged: @escaping (Task<Void, Never>?) -> Void = { _ in },
        onPairingForgotten: @escaping (URL) -> Void = { _ in },
        onSwitchHost: ((IOSPairedHostProfile) -> Void)? = nil,
        onOpenHostSheet: ((IOSHostWorkspacePickerSheet.Tab) -> Void)? = nil,
        onConnected: @escaping (ModelInfo, String) -> Void
    ) {
        self.existingModel = existingModel
        self.embedded = embedded
        self.presentsPasteControl = presentsPasteControl
        self.activeHostSettings = activeHostSettings
        self.isHostActive = isHostActive
        self.onActivateHost = onActivateHost
        self.onConnected = onConnected
        self.onPairingForgotten = onPairingForgotten
        self.onSwitchHost = onSwitchHost
        self.onOpenHostSheet = onOpenHostSheet
        self.onDraftChanged = onDraftChanged
        self.onVerificationChanged = onVerificationChanged
        _hostURL = State(initialValue: existingModel?.baseURL ?? "")
        _manualExpanded = State(initialValue: existingModel?.baseURL?.isEmpty != false && IOSPairedHostRoster.loadProfiles().isEmpty)
        _accessToken = State(initialValue: "")
    }

    @State private var pairedHost: IOSHostPairingTarget?

    private struct HostLookup: Equatable {
        let endpoint: URL?
        let justVerified: Bool
    }

    private var activeProfile: IOSPairedHostProfile? {
        rosterProfiles.first { $0.id == activeRosterHostID }
    }

    private var inactiveProfiles: [IOSPairedHostProfile] {
        rosterProfiles.filter { $0.id != activeRosterHostID }
    }

    private func reloadRoster() {
        rosterProfiles = IOSPairedHostRoster.loadProfiles()
        activeRosterHostID = IOSPairedHostRoster.activeHostID()
    }

    private func switchToProfile(_ profile: IOSPairedHostProfile) {
        guard !isConnecting else { return }
        guard IOSPairedHostRoster.hasCredentials(for: profile),
              let selected = IOSPairedHostRoster.setActiveHost(id: profile.id) else {
            hostActionError = String(localized: "model.host.roster.missing_credentials")
            return
        }
        showingPairingMethods = false
        savedHostURLBeforeAdd = nil
        hostURL = selected.baseURLString
        manualExpanded = false
        importedSetup = nil
        hasEditedHostURL = false
        accessToken = ""
        errorMessage = nil
        if let onSwitchHost {
            onSwitchHost(selected)
        } else {
            let switched = ModelSelectionManager.webBackendModel(
                baseURL: selected.baseURLString,
                pinnedCertificateSHA256: selected.tlsCertificateSHA256
            )
            onConnected(switched, selected.hostID)
        }
        reloadRoster()
    }

    private func hostModelSummary(for profile: IOSPairedHostProfile) -> String {
        let formatSummary: (String, Int) -> String = { primary, count in
            count > 1 ? mFmt("model.host.card.models_count_format", "%@ (%lld total)", primary, Int64(count)) : primary
        }
        if let settings = activeHostSettings {
            let enabled = settings.model_profiles.filter(\.enabled)
            guard !enabled.isEmpty else { return mLoc("model.host.models.empty", "Add or enable a model on the computer.") }
            let primary = enabled.first(where: { settings.isDefaultModel($0) })?.displayName ?? enabled[0].displayName
            return formatSummary(primary, enabled.count)
        }
        return profile.lastModelNames.first.map { formatSummary($0, profile.lastModelNames.count) } ?? "—"
    }

    private func probeSavedHosts() async {
        let snapshot = IOSPairedHostRoster.loadProfiles()
        guard !snapshot.isEmpty else { return }
        await withTaskGroup(of: (IOSPairedHostProfile, Bool, Int?, String).self) { group in
            for profile in snapshot {
                guard let url = profile.baseURL, let token = IOSPairedHostRoster.token(for: profile), !token.isEmpty else { continue }
                group.addTask {
                    let result = await WebAgentProvider.probeHostLatency(baseURL: url, token: token, pinnedCertificateSHA256: profile.tlsCertificateSHA256, expectedHostID: profile.hostID)
                    return (profile, result.isReachable, result.latencyMs, result.transport)
                }
            }
            for await (profile, reachable, latencyMs, transport) in group {
                guard !Task.isCancelled else { return }
                IOSPairedHostRoster.updateMetadata(hostID: profile.hostID, baseURLString: profile.baseURLString,
                                                   latencyMs: latencyMs, isReachable: reachable, transport: transport)
            }
        }
        if !Task.isCancelled { reloadRoster() }
    }

    private func conversationsEntry(_ host: IOSHostPairingTarget) -> some View {
        IOSHostConversationsEntry {
            focusConnectionField(nil)
            conversationHost = host
        }
        .accessibilityIdentifier("model.host.active.conversations")
    }

    /// An already paired computer can be active before its optional roster
    /// entry exists. Render the same controls using the verified target alone.
    private func connectionProfile(for target: IOSHostPairingTarget) -> IOSPairedHostProfile {
        let identity = activeHostSettings?.host_identity
        let name = identity?.id == target.hostID ? identity?.effectiveDisplayName : nil
        return IOSPairedHostProfile(
            id: target.hostID, hostID: target.hostID,
            displayName: IOSPairedHostProfile.computerName(for: target.url, reported: name),
            baseURLString: target.url.absoluteString
        )
    }

    @ViewBuilder
    private func activeHostCard(_ profile: IOSPairedHostProfile, inRoster: Bool) -> some View {
        let isOnline = activeHostSettings != nil || profile.isReachable == true
        let isOffline = activeHostSettings == nil && profile.isReachable == false
        let transport = iosTransportTitle(profile.lastTransport ?? profile.baseURL.map(IOSPairedHostRoster.transportLabel(for:)) ?? "Direct")
        let wsDisplay = (activeHostSettings?.effectiveWorkspaceRoot ?? profile.lastWorkspaceRoot).map(IOSPairedHostRoster.abbreviateWorkspacePath) ?? "—"
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: DesignTokens.spacing_md) {
                    Image(systemName: "desktopcomputer")
                        .font(.title3).foregroundStyle(DesignTokens.contentColor)
                        .frame(width: DesignTokens.spacing_xl).accessibilityHidden(true)
                    Text(profile.computerName).font(.headline).foregroundStyle(DesignTokens.contentColor)
                        .lineLimit(2).truncationMode(.middle)
                    Spacer(minLength: 0)
                    if isHostActive {
                        Text(mLoc("model.host.active_badge", "Default"))
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if inRoster { hostMenu(for: profile) }
                }
                .frame(minHeight: DesignTokens.rowHeightCompact)
                // Give verification and transport their own line. The menu and
                // default indicator must never squeeze a status into a column.
                Group {
                    if let url = profile.baseURL, verifiedAddress == hostURL, accessToken.isEmpty,
                       let verified = IOSHostConnectionDraftPolicy.endpoint(hostURL),
                       AppleHostConnectionSetup.sameEndpoint(url, verified) {
                        HStack(spacing: DesignTokens.spacing_sm) {
                            HStack(spacing: DesignTokens.spacing_xs) {
                                Image(systemName: "checkmark.circle").accessibilityHidden(true)
                                Text("chat.host_pairing.verified")
                            }
                            .foregroundStyle(DesignTokens.successColor)
                            .accessibilityElement(children: .combine)
                            .accessibilityIdentifier("model.web_host.verified")
                            Text("·").accessibilityHidden(true)
                            Text(iosTransportTitle(IOSPairedHostRoster.transportLabel(for: url)))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .accessibilityIdentifier("model.host.transport_badge")
                        }
                    } else {
                        hostStatusRow(profile, isOnline: isOnline, isOffline: isOffline, transport: transport,
                                      dotSize: 7, includeRelativeWhenUnknown: false)
                            .accessibilityElement(children: .combine)
                            .accessibilityIdentifier("model.host.transport_badge")
                    }
                }
                .font(.subheadline.weight(.medium))
                .padding(.leading, DesignTokens.spacing_xl + DesignTokens.spacing_md)
            }
            .padding(.top, DesignTokens.spacing_xs)
            .padding(.bottom, DesignTokens.spacing_md)
            if let url = profile.baseURL {
                Divider()
                conversationsEntry(IOSHostPairingTarget(url: url, hostID: profile.hostID))
                    .padding(.vertical, DesignTokens.spacing_xs)
            }
            Divider()
            hostActiveActionRow(symbol: "folder", title: mLoc("model.host.workspace.title", "Workspace Directory"), subtitle: wsDisplay, truncationMode: .middle, identifier: "model.host.active.switch_workspace", tab: .workspace)
            Divider().padding(.leading, DesignTokens.spacing_xl + DesignTokens.spacing_md)
            hostActiveActionRow(symbol: "square.stack.3d.up", title: mLoc("chat.host_workspace.models_section", "Models on the computer"), subtitle: hostModelSummary(for: profile), truncationMode: .tail, identifier: "model.host.active.view_models", tab: .models)
            if !isHostActive, let onActivateHost {
                Divider()
                Button(action: onActivateHost) {
                    Label(mLoc("model.host.use_default", "Use"), systemImage: "checkmark.circle")
                        .font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                        .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightCompact, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .padding(.vertical, DesignTokens.spacing_xs)
                .accessibilityIdentifier("model.host.active.use")
            }
        }
        .padding(.horizontal, DesignTokens.spacing_lg)
        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("model.host.active_card")
    }

    @ViewBuilder
    private func hostStatusRow(_ profile: IOSPairedHostProfile, isOnline: Bool, isOffline: Bool, transport: String, dotSize: CGFloat, includeRelativeWhenUnknown: Bool) -> some View {
        HStack(spacing: 5) {
            Circle().fill(isOnline ? DesignTokens.successColor : (isOffline ? Color.secondary : (includeRelativeWhenUnknown ? Color.secondary.opacity(0.6) : DesignTokens.warningColor))).frame(width: dotSize, height: dotSize)
            if isOnline {
                let online = mLoc("model.host.status.online", "Online")
                Text(profile.lastLatencyMs.map { "\(online) · \(transport) · \($0)ms" } ?? "\(online) · \(transport)").foregroundStyle(DesignTokens.successColor)
            } else if isOffline {
                AppleRelativeTime(date: profile.lastConnectedAt) { "\(mLoc("model.host.status.offline", "Offline")) · \(transport) · \($0)" }.foregroundStyle(.secondary)
            } else if includeRelativeWhenUnknown {
                AppleRelativeTime(date: profile.lastConnectedAt) { "\(transport) · \($0)" }.foregroundStyle(.secondary)
            } else {
                Text(transport).foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private func hostMenu(for profile: IOSPairedHostProfile, switchTitle: String? = nil) -> some View {
        Menu {
            if let switchTitle {
                Button { switchToProfile(profile) } label: { Label(switchTitle, systemImage: "arrow.left.arrow.right") }
            }
            if switchTitle == nil, savedRelay == nil, let url = profile.baseURL,
               let current = IOSHostConnectionDraftPolicy.endpoint(hostURL), AppleHostConnectionSetup.sameEndpoint(url, current) {
                Button {
                    manualExpanded = true
                    focusConnectionField(.url)
                } label: { Label("model.web_host.setup", systemImage: "keyboard") }
            }
            Button { renameDraft = profile.computerName; renameTarget = profile } label: { Label(mLoc("model.host.roster.rename", "Rename"), systemImage: "pencil") }
            if switchTitle != nil || pairedHost?.hostID != profile.hostID {
                Button(role: .destructive) { removeTarget = profile } label: { Label(mLoc("model.host.roster.remove", "Remove"), systemImage: "trash") }
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.body.weight(.medium)).foregroundStyle(DesignTokens.secondaryContentColor)
                .frame(width: 44, height: 44).contentShape(Rectangle())
        }
        .accessibilityLabel(Text("More"))
        .accessibilityValue(Text(verbatim: profile.computerName))
        .accessibilityIdentifier("model.host.roster.menu.\(profile.id)")
    }

    @ViewBuilder
    private func hostActiveActionRow(symbol: String, title: String, subtitle: String, truncationMode: Text.TruncationMode, identifier: String, tab: IOSHostWorkspacePickerSheet.Tab) -> some View {
        Button { onOpenHostSheet?(tab) } label: {
            HStack(spacing: DesignTokens.spacing_md) {
                Image(systemName: symbol)
                    .font(.body).foregroundStyle(DesignTokens.secondaryContentColor)
                    .frame(width: DesignTokens.spacing_xl).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
                    Text(title).font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                    Text(subtitle).font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor)
                        .lineLimit(tab == .models ? 3 : 1).truncationMode(truncationMode)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: DesignTokens.spacing_xs)
                Image(systemName: "chevron.forward")
                    .font(.footnote.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
                    .accessibilityHidden(true)
            }
            .frame(minHeight: DesignTokens.rowHeightCompact)
            .padding(.vertical, DesignTokens.spacing_sm)
            .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileControl)
        .disabled(onOpenHostSheet == nil)
        .accessibilityIdentifier(identifier)
    }

    @ViewBuilder
    private func inactiveHostRow(_ profile: IOSPairedHostProfile) -> some View {
        let isOnline = profile.isReachable == true, isOffline = profile.isReachable == false
        let transport = iosTransportTitle(profile.lastTransport ?? profile.baseURL.map(IOSPairedHostRoster.transportLabel(for:)) ?? "Direct")
        let actionTitle = isOffline ? mLoc("model.host.roster.reconnect", "Reconnect") : mLoc("model.host.roster.switch", "Switch")
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 10) {
                Image(systemName: profile.displayName.localizedCaseInsensitiveContains("macbook") ? "laptopcomputer" : "desktopcomputer").font(.title3).foregroundStyle(.secondary).frame(width: 26)
                VStack(alignment: .leading, spacing: 3) {
                    Text(profile.computerName).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                    hostStatusRow(profile, isOnline: isOnline, isOffline: isOffline, transport: transport, dotSize: 6, includeRelativeWhenUnknown: true).font(.caption)
                }
                Spacer(minLength: 4)
                Button(actionTitle) { switchToProfile(profile) }.buttonStyle(.bordered).controlSize(.small).disabled(isConnecting).accessibilityIdentifier("model.host.roster.switch.\(profile.id)")
                hostMenu(for: profile, switchTitle: actionTitle)
            }
            if let ws = profile.lastWorkspaceRoot, !ws.isEmpty {
                HStack(spacing: 6) {
                    Image(systemName: "folder").font(.caption).foregroundStyle(.secondary)
                    Text(IOSPairedHostRoster.abbreviateWorkspacePath(ws)).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }.padding(.leading, 36)
            }
        }.padding(.vertical, 4)
    }

    private func review(_ link: IOSMobilePairingLink) {
        guard !isConnecting, pendingInvitation == nil else { return }
        focusConnectionField(nil)
        lanBrowser.stop()
        showLanDiscovery = false
        errorMessage = nil
        pendingInvitation = link
    }

    private func receiveSetup(_ text: String) {
        guard !isConnecting, pendingInvitation == nil else { return }
        do {
            review(try IOSMobilePairingLink(text))
            return
        } catch {
            guard error == .invalid else { errorMessage = error.message; return }
        }
        if let setup = AppleHostConnectionSetup.decode(text) {
            focusConnectionField(nil)
            showingPairingMethods = false
            savedHostURLBeforeAdd = nil
            importedSetup = setup
            manualExpanded = true
            hasEditedHostURL = true
            hostURL = setup.origin.absoluteString
            accessToken = setup.accessToken
            errorMessage = nil
        } else {
            errorMessage = String(localized: "model.web_host.invalid_setup")
        }
    }

    @ViewBuilder private var validationError: some View {
        if !isConnecting, let errorMessage, !errorMessage.isEmpty {
            Label(errorMessage, systemImage: "exclamationmark.triangle.fill")
                .font(.subheadline).foregroundStyle(DesignTokens.dangerColor).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 6)
                .accessibilityElement(children: .combine).accessibilityIdentifier("model.web_host.validation_error")
        }
    }

    @ViewBuilder private func invitationReview(_ invitation: IOSMobilePairingLink) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 10) {
                Label("model.web_host.relay_detected", systemImage: "qrcode")
                    .font(.headline)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("model.web_host.scan_result")
                Text("model.web_host.scan.role")
                LabeledContent {
                    Text(verbatim: invitation.invitationID)
                        .font(.title2.monospaced().weight(.semibold))
                        .tracking(1.5)
                        .foregroundStyle(.primary)
                        .speechSpellsOutCharacters(true)
                } label: {
                    Text("model.web_host.scan.invitation_id").font(.body.weight(.medium))
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md))
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("model.web_host.invitation_id")
                Text("model.web_host.scan.trust")
                validationError
                if isConnecting {
                    Text("model.web_host.checking.detail").accessibilityIdentifier("model.web_host.checking")
                }
            }
            .font(.subheadline)
            .foregroundStyle(.primary)
            .padding(.vertical, 6)
        }
        Section {
            connectButton(paired: false, prominent: true)
            Button(errorMessage == nil ? LocalizedStringKey("model.web_host.clear_link") : LocalizedStringKey("model.web_host.scan.choose_another")) {
                pendingInvitation = nil
                errorMessage = nil
            }
            .frame(maxWidth: .infinity, minHeight: 44)
            .accessibilityIdentifier("model.web_host.clear_link")
        }
        .listRowInsets(EdgeInsets())
        .listRowSeparator(.hidden)
        .listRowBackground(Color.clear)
    }

    private var savedRelay: URL? {
        guard !hasEditedHostURL, let url = IOSHostConnectionDraftPolicy.endpoint(hostURL),
              AppleHostConnectionSetup.isRelayLogicalOrigin(url) else { return nil }
        return url
    }

    private var showsConnectionAction: Bool { manualExpanded || savedRelay != nil || hasEditedHostURL }

    @ViewBuilder
    private func peerMethodHeader(
        icon: String,
        title: String,
        badge: String,
        description: String,
        accent: Color,
        identifier: String
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(systemName: icon)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(accent)
                    .accessibilityHidden(true)
                Text(verbatim: title)
                    .font(.headline)
                    .foregroundStyle(DesignTokens.contentColor)
                Spacer(minLength: 4)
                Text(verbatim: badge)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(accent)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(accent.opacity(colorScheme == .dark ? 0.20 : 0.12), in: Capsule())
            }
            Text(verbatim: description)
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(identifier)
    }

    @ViewBuilder
    private func directLanInputs(paired: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            validationError
            IOSComputerAddressField(
                address: Binding(get: { hostURL }, set: { value in
                    guard hostURL != value, !isConnecting, pendingInvitation == nil else { return }
                    hasEditedHostURL = true
                    accessToken = ""
                    importedSetup = nil
                    hostURL = value
                    errorMessage = nil
                }),
                focused: $addressFocused,
                receiveSetup: receiveSetup,
                onSubmit: { focusConnectionField(.token) }
            )
            .frame(minHeight: 44)
            .privacySensitive()
            Divider()
            // Verification owns an immutable copy until it completes. Empty
            // the secure control while it is still mounted, before a successful
            // pairing removes it. A retry restores the user's original input.
            let tokenLabel = mLoc("model.web_host.token", "Access token")
            SecureField(tokenLabel, text: Binding(
                get: { isConnecting ? "" : accessToken }, set: { value in
                    guard !isConnecting else { return }
                    if value.contains("#") && value.contains("psk=") { receiveSetup(value) }
                    else { accessToken = value }
                }
            ), prompt: .nolaFieldPrompt(tokenLabel))
                .textContentType(.oneTimeCode).focused($tokenFocused).submitLabel(.go)
                .onSubmit { if pendingInvitation == nil { connect() } }
                .keyboardType(.asciiCapable).textInputAutocapitalization(.never).autocorrectionDisabled()
                .accessibilityIdentifier("model.web_host.token_field").frame(minHeight: 44)
        }.disabled(isConnecting)
        if paired {
            Text("model.web_host.saved_token_hint").font(.subheadline).foregroundStyle(.primary)
        }
    }

    private func manualConnection(paired: Bool) -> some View {
        DisclosureGroup(isExpanded: $manualExpanded) {
            Text("model.web_host.setup.lan")
                .font(.subheadline).foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.bottom, 8)
            directLanInputs(paired: paired)
        } label: {
            HStack(spacing: DesignTokens.spacing_md) {
                Image(systemName: "keyboard").frame(width: DesignTokens.spacing_xl).accessibilityHidden(true)
                Text("model.web_host.setup").fixedSize(horizontal: false, vertical: true)
            }
            .font(.body).foregroundStyle(DesignTokens.contentColor)
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true, toggleIdentifier: "model.web_host.manual"))
        .onChange(of: manualExpanded) { _, open in
            if !open { focusConnectionField(nil) }
        }
    }

    private var pairingModeControl: some View {
        Button {
            focusConnectionField(nil)
            lanBrowser.stop()
            showLanDiscovery = false
            withAnimation(DesignTokens.revealAnimation) {
                if showingPairingMethods {
                    showingPairingMethods = false
                    manualExpanded = false
                    if let saved = savedHostURLBeforeAdd {
                        hostURL = saved
                        savedHostURLBeforeAdd = nil
                    }
                    hasEditedHostURL = false
                    accessToken = ""
                    importedSetup = nil
                    errorMessage = nil
                } else {
                    savedHostURLBeforeAdd = hostURL
                    hostURL = ""
                    hasEditedHostURL = false
                    accessToken = ""
                    importedSetup = nil
                    errorMessage = nil
                    manualExpanded = true
                    showingPairingMethods = true
                }
            }
        } label: {
            HStack(spacing: DesignTokens.spacing_md) {
                Image(systemName: showingPairingMethods ? "chevron.backward" : "plus")
                    .frame(width: DesignTokens.spacing_xl).accessibilityHidden(true)
                Text(showingPairingMethods
                     ? mLoc("model.host.back_paired", "Back to paired computers")
                     : mLoc("model.host.add_host", "Add a computer"))
                    .font(.body.weight(.medium))
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .foregroundStyle(DesignTokens.contentColor)
            .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightCompact, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileControl)
        .accessibilityIdentifier(showingPairingMethods ? "model.host.add_close" : "model.host.add_host")
    }

    private var discoverRow: some View {
        Button {
            if lanBrowser.isSearching {
                lanBrowser.stop()
                showLanDiscovery = false
            } else {
                showLanDiscovery = true
                lanBrowser.start()
            }
        } label: {
            HStack(spacing: DesignTokens.spacing_md) {
                Group {
                    if lanBrowser.isSearching { ProgressView().controlSize(.small) }
                    else { Image(systemName: "dot.radiowaves.left.and.right") }
                }
                .frame(width: DesignTokens.spacing_xl)
                .accessibilityHidden(true)
                Text(lanBrowser.isSearching ? mLoc("model.host.lan.scanning", "Looking for computers…") : mLoc("model.host.lan.discover", "Find computers on this network"))
                    .font(.body).multilineTextAlignment(.leading)
                Spacer(minLength: 0)
            }
            .foregroundStyle(DesignTokens.contentColor)
            .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightCompact)
            .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileControl)
        .accessibilityIdentifier("model.host.lan.discover")
    }

    private var pasteSetupRow: some View {
        HStack(spacing: DesignTokens.spacing_md) {
            Image(systemName: "doc.on.clipboard")
                .frame(width: DesignTokens.spacing_xl).accessibilityHidden(true)
                .foregroundStyle(DesignTokens.contentColor)
            Text("model.web_host.setup_payload")
                .foregroundStyle(DesignTokens.contentColor)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("model.web_host.paste_title")
            Spacer(minLength: 0)
            // The system paste control mounts after the pasteboard connection
            // warms up. Size the slot from its localized label so long row
            // titles already wrap correctly on the first frame.
            ZStack(alignment: .trailing) {
                Text("model.web_host.paste_short")
                    .font(.body)
                    .padding(.horizontal, DesignTokens.spacing_md)
                    .hidden().accessibilityHidden(true)
                if pasteboardReady {
                    PasteButton(payloadType: String.self) { values in
                        receiveSetup(values.count == 1 ? values[0] : "")
                    }
                    .labelStyle(.titleOnly).controlSize(.regular).tint(DesignTokens.primaryColor)
                    .buttonBorderShape(.capsule)
                    .fixedSize()
                    .disabled(isConnecting)
                    .accessibilityLabel(Text("model.web_host.paste_setup"))
                    .accessibilityIdentifier("model.web_host.paste_setup")
                    .transition(.opacity)
                }
            }
            .fixedSize()
            .animation(DesignTokens.revealAnimation, value: pasteboardReady)
        }
        .frame(minHeight: DesignTokens.rowHeightCompact)
    }

    @ViewBuilder private func connectionSections(pairedURL: URL?) -> some View {
        let relayText = AppleRelayText(locale)
        let hasComputer = !rosterProfiles.isEmpty || pairedURL != nil
        let addingComputer = !hasComputer || showingPairingMethods
        let recheckInOverview = embedded && !addingComputer && pairedURL != nil && !manualExpanded && accessToken.isEmpty
        // Keep setup actions out of the paired overview. Editing an existing
        // direct address remains available from that computer's menu.
        let canEditAddress = savedRelay == nil && !showingPairingMethods &&
            (!hasComputer || !embedded || manualExpanded || hasEditedHostURL || (pairedURL == nil && activeProfile == nil))
        let usePairedTarget = rosterProfiles.isEmpty && activeRosterHostID == nil &&
            !hasEditedHostURL && existingModel?.isWebBackend == true && pairedURL != nil
        let overview = activeProfile ?? (usePairedTarget ? pairedHost.map(connectionProfile(for:)) : nil)
        if !showingPairingMethods, let overview {
            Section {
                activeHostCard(overview, inRoster: !usePairedTarget)
                    .id(ConnectionRow.active)
                    .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0)).listRowBackground(Color.clear)
            }
        }
        if !showingPairingMethods && !inactiveProfiles.isEmpty {
            Section { ForEach(inactiveProfiles) { inactiveHostRow($0) } }
            header: { Text(mLoc("model.host.roster.previous_section", "Other paired computers")) }
        }

        if hasComputer && !addingComputer {
            Section {
                pairingModeControl.id(ConnectionRow.computers)
                if recheckInOverview {
                    connectButton(paired: true, inOverview: true)
                }
            }
        }

        if addingComputer {
            // Peer Card 1: Cross-network Encrypted Relay (QR scan / photo / paste link)
            Section {
                if hasComputer { pairingModeControl.id(ConnectionRow.computers) }
                peerMethodHeader(
                    icon: "lock.shield",
                    title: relayText("connections.share.mobile.relayTitle"),
                    badge: relayText("connections.share.mobile.relayBadge"),
                    description: relayText("connections.share.mobile.relayDesc"),
                    accent: DesignTokens.primaryColor,
                    identifier: "model.host.peer.relay"
                )
                IOSMobilePairingInput(showHandoffGuide: !hasComputer, onRead: review)
                if presentsPasteControl { pasteSetupRow }
            }

            // Peer Card 2: Same-Wi-Fi Direct LAN (expanded by default — zero relay, zero quota)
            Section {
                peerMethodHeader(
                    icon: "wifi",
                    title: relayText("connections.share.mobile.lanPeerTitle"),
                    badge: relayText("connections.share.mobile.lanPeerBadge"),
                    description: relayText("connections.share.mobile.lanPeerDesc"),
                    accent: DesignTokens.successColor,
                    identifier: "model.host.peer.lan"
                )
                discoverRow
                if showLanDiscovery {
                    if let lanError = lanBrowser.lastError, !lanError.isEmpty {
                        Label(lanError, systemImage: "exclamationmark.triangle.fill")
                            .font(.subheadline).foregroundStyle(DesignTokens.dangerColor)
                    }
                    if lanBrowser.hosts.isEmpty {
                        if lanBrowser.lastError?.isEmpty != false {
                            Text(lanBrowser.isSearching
                                 ? mLoc("model.host.lan.searching_hint", "Looking for computers with sharing turned on in Nola…")
                                 : mLoc("model.host.lan.none_found", "No computers found. Check that both devices are on the same network or paste a pairing link below."))
                                .font(.subheadline).foregroundStyle(.primary)
                        }
                    } else {
                        ForEach(lanBrowser.hosts) { discovered in
                            Button {
                                hostURL = discovered.origin.absoluteString; hasEditedHostURL = true; accessToken = ""; importedSetup = nil
                                errorMessage = nil
                                lanBrowser.stop()
                                showLanDiscovery = false
                                manualExpanded = true
                                focusConnectionField(.token)
                            } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: "desktopcomputer").foregroundStyle(DesignTokens.primaryColor)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(discovered.displayName).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                                        Text(discovered.origin.absoluteString).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                                    }
                                    Spacer(minLength: 4)
                                    if discovered.tailcatAvailable {
                                        Text(mLoc("model.host.transport.tailcat", "Tailcat")).font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                                            .padding(.horizontal, 6).padding(.vertical, 2).background(DesignTokens.rowFillColor, in: Capsule())
                                    }
                                    Text(mLoc("model.host.lan.select", "Use")).font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                                }
                            }.accessibilityIdentifier("model.host.lan.item.\(discovered.id)")
                        }
                    }
                }
                directLanInputs(paired: pairedURL != nil).id(ConnectionRow.setup)
            } footer: {
                if isConnecting { Text("model.web_host.checking.detail").accessibilityIdentifier("model.web_host.checking") }
                else if pairedURL == nil && errorMessage?.isEmpty != false {
                    Text(mLoc("model.web_host.connection.footer", "Nola verifies the computer before saving the token in this device’s Keychain."))
                }
            }

            if embedded {
                Section {
                    connectButton(paired: pairedURL != nil, prominent: true)
                }.listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
            }
        } else if canEditAddress || errorMessage?.isEmpty == false || (isConnecting && !recheckInOverview) {
            Section {
                if canEditAddress {
                    manualConnection(paired: pairedURL != nil).id(ConnectionRow.setup)
                }
                if !manualExpanded || !canEditAddress { validationError }
            } footer: {
                if isConnecting { Text("model.web_host.checking.detail").accessibilityIdentifier("model.web_host.checking") }
                else if canEditAddress && manualExpanded && pairedURL == nil && errorMessage?.isEmpty != false {
                    Text(mLoc("model.web_host.connection.footer", "Nola verifies the computer before saving the token in this device’s Keychain."))
                }
            }

            if embedded && !recheckInOverview && (showsConnectionAction || pairedURL != nil) {
                Section {
                    connectButton(paired: pairedURL != nil, prominent: pairedURL == nil || !accessToken.isEmpty)
                }.listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
            }
        }

        if !showingPairingMethods, let pairedHost, pairedURL != nil {
            Section {
                Button(role: .destructive) { pairingToForget = pairedHost } label: {
                    HStack(spacing: DesignTokens.spacing_md) {
                        Image(systemName: "trash").frame(width: DesignTokens.spacing_xl).accessibilityHidden(true)
                        Text(mLoc("model.web_host.forget_pairing", "Forget this computer"))
                            .font(.body.weight(.medium))
                    }
                    .foregroundStyle(DesignTokens.dangerColor)
                    .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightCompact, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .disabled(isConnecting)
                .accessibilityIdentifier("model.web_host.forget_pairing")
            }
        }
    }

    var body: some View {
        let lookup = HostLookup(endpoint: pendingInvitation == nil ? IOSHostConnectionDraftPolicy.endpoint(hostURL) : nil,
                                justVerified: hostURL == verifiedAddress)
        let pairedURL = pairedHost.flatMap { saved in
            lookup.endpoint.flatMap { AppleHostConnectionSetup.sameEndpoint($0, saved.url) ? saved.url : nil }
        }
        return ScrollViewReader { proxy in
            Form {
                Group {
                    if let pendingInvitation { invitationReview(pendingInvitation) }
                    else { connectionSections(pairedURL: pairedURL) }
                }
                .listRowBackground(DesignTokens.surfaceColor)
                .listRowSeparatorTint(DesignTokens.borderColor)
            }
            .nolaGroupedSurface()
            .contentMargins(.top, DesignTokens.spacing_md, for: .scrollContent)
            .listSectionSpacing(DesignTokens.spacing_lg)
            .animation(DesignTokens.disclosureAnimation, value: showLanDiscovery)
            .safeAreaPadding(.bottom, embedded ? 24 : 0)
            .onChange(of: showingPairingMethods) { _, open in
                if open {
                    proxy.scrollTo(ConnectionRow.computers, anchor: .top)
                } else if !hasEditedHostURL {
                    // Close returns to the paired computer. Manual setup and
                    // pasted configurations keep their own editor in view.
                    proxy.scrollTo(ConnectionRow.active, anchor: .top)
                }
            }
            // A long roster can keep the address field outside Form's visible rows.
            // Reveal it when adding a computer, without scrolling on every keystroke.
            .onChange(of: addressFocused) { _, focused in
                if focused && manualExpanded && !rosterProfiles.isEmpty {
                    proxy.scrollTo(ConnectionRow.setup, anchor: .top)
                }
            }
            .onChange(of: verifiedAddress) { _, address in
                // Pairing is already committed. Show the verified computer and
                // its conversation action, not the secondary verification form.
                if embedded && address != nil { proxy.scrollTo(ConnectionRow.active, anchor: .top) }
            }
        }
        .disabled(isConnecting)
        .standaloneModelTitle(String(localized: "model.web_host.title"), embedded: embedded)
        .navigationBarTitleDisplayMode(.inline)
        .sheet(isPresented: optionalPresented($conversationHost)) {
            if let conversationHost {
                IOSHostConversationPicker(expectedEndpoint: conversationHost.url, expectedHostID: conversationHost.hostID) {
                    self.conversationHost = nil
                }
            }
        }
        .toolbar {
            if !embedded {
                ToolbarItem(placement: .cancellationAction) {
                    Button(isConnecting ? NSLocalizedString("model.web_host.cancel_verification", comment: "") : L10n.cancel) {
                        if isConnecting { connectionTask?.cancel() }
                        else if hasDraft { focusConnectionField(nil); confirmsDiscard = true }
                        else { dismiss() }
                    }
                    .accessibilityIdentifier(isConnecting ? "model.web_host.cancel_verification" : "model.web_host.close")
                }
                if pendingInvitation == nil && (showsConnectionAction || showingPairingMethods || pairedURL != nil) {
                    ToolbarItem(placement: .confirmationAction) { connectButton(paired: pairedURL != nil) }
                }
            }
        }
        .task(id: presentsPasteControl) {
            guard presentsPasteControl, !pasteboardReady else { return }
            // UIKit may wait for the pasteboard daemon the first time it is contacted.
            // Warm its connection off the main actor; contents are delivered only by the native paste gesture.
            let connection = pasteboardConnection ?? Task.detached(priority: .utility) {
                _ = UIPasteboard.general.changeCount
            }
            pasteboardConnection = connection
            await connection.value
            if !Task.isCancelled { pasteboardReady = true }
        }
        .interactiveDismissDisabled(!embedded && (hasDraft || isConnecting))
        .alert(Text("model.web_host.title"), isPresented: optionalPresented($hostActionError)) {
            Button(L10n.ok, role: .cancel) { hostActionError = nil }
        } message: { Text(hostActionError ?? "") }
        .alert(LocalizedStringKey("model.setup.discard_title"), isPresented: $confirmsDiscard) {
            Button("model.setup.discard", role: .destructive) { dismiss() }
            Button("model.setup.keep_editing", role: .cancel) {}
        }
        .task(id: lookup) {
            // Empty addresses and invitation links never need a Keychain lookup.
            guard let url = lookup.endpoint else { pairedHost = nil; return }
            if hasEditedHostURL && !lookup.justVerified {
                do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
            }
            guard !Task.isCancelled else { return }
            let identity = await Task.detached(priority: .userInitiated) {
                ModelSelectionManager.pairedWebHostIdentity(for: url)
            }.value
            guard !Task.isCancelled else { return }
            pairedHost = identity.map { IOSHostPairingTarget(url: url, hostID: $0) }
        }
        .alert(Text("chat.host_pairing.forget.confirm.title"), isPresented: optionalPresented($pairingToForget), presenting: pairingToForget) { target in
            Button("chat.host_pairing.forget.confirm.action", role: .destructive) {
                guard ModelSelectionManager.forgetPairedComputer(target) else {
                    errorMessage = String(localized: "model.web_host.error.forget")
                    return
                }
                let url = target.url
                onPairingForgotten(url)
                reloadRoster()
                pairedHost = nil
                showingPairingMethods = false
                verifiedAddress = nil
                importedSetup = nil
                accessToken = ""
                if let current = IOSHostConnectionDraftPolicy.endpoint(hostURL), AppleHostConnectionSetup.sameEndpoint(current, url) {
                    focusConnectionField(nil)
                    hostURL = ""
                    savedHostURLBeforeAdd = nil
                    hasEditedHostURL = false
                    manualExpanded = true
                }
                errorMessage = nil
            }
            .accessibilityIdentifier("chat.host_pairing.forget.confirm.action")
            Button("common.cancel", role: .cancel) {}
        } message: { _ in Text("model.web_host.forget_pairing.footer") }
        .alert(mLoc("model.host.roster.rename_title", "Rename Host"), isPresented: optionalPresented($renameTarget), presenting: renameTarget) { target in
            TextField(mLoc("model.host.roster.name_placeholder", "Host name"), text: $renameDraft)
            Button(L10n.cancel, role: .cancel) { renameTarget = nil }
            Button(L10n.done) { IOSPairedHostRoster.renameHost(id: target.id, displayName: renameDraft); reloadRoster(); renameTarget = nil }
        }
        .alert(mLoc("model.host.roster.remove_title", "Remove Host?"), isPresented: optionalPresented($removeTarget), presenting: removeTarget) { target in
            Button(mLoc("model.host.roster.remove", "Remove"), role: .destructive) {
                let wasActive = target.id == activeRosterHostID
                guard IOSPairedHostRoster.removeHost(id: target.id, expected: target) != nil else {
                    errorMessage = String(localized: "model.web_host.error.forget")
                    return
                }
                reloadRoster()
                showingPairingMethods = false
                if let url = target.baseURL {
                    guard ModelSelectionManager.removeForgottenComputerProfile(at: url) else {
                        errorMessage = String(localized: "model.web_host.error.forget")
                        return
                    }
                    onPairingForgotten(url)
                    if wasActive {
                        pairedHost = nil
                        verifiedAddress = nil
                        importedSetup = nil
                        accessToken = ""
                        hostURL = ""
                        savedHostURLBeforeAdd = nil
                        manualExpanded = true
                    }
                }
                removeTarget = nil
            }
            Button(L10n.cancel, role: .cancel) { removeTarget = nil }
        } message: { Text($0.computerName) }
        .onAppear { reloadRoster() }
        .task(id: rosterProfiles.map(\.baseURLString).sorted()) { await probeSavedHosts() }
        .onChange(of: activeHostSettings) { _, _ in reloadRoster() }
        .onChange(of: existingModel?.baseURL) { oldValue, newValue in
            guard !isConnecting, pendingInvitation == nil else { return }
            if !hasEditedHostURL || hostURL == (oldValue ?? "") { hostURL = newValue ?? ""; hasEditedHostURL = false }
        }
        .onChange(of: hostURL) { _, value in
            if verifiedAddress != value { verifiedAddress = nil }
            errorMessage = nil
        }
        .onChange(of: accessToken) { _, value in if !value.isEmpty { verifiedAddress = nil; errorMessage = nil } }
        .onChange(of: hasDraft, initial: true) { _, value in onDraftChanged(value) }
        .onDisappear { connectionTask?.cancel(); lanBrowser.stop() }
    }

    @ViewBuilder
    private func connectButton(paired: Bool, prominent: Bool = false, inOverview: Bool = false) -> some View {
        let button = Button {
            connect()
        } label: {
            Group {
                if inOverview {
                    HStack(spacing: DesignTokens.spacing_md) {
                        Group {
                            if isConnecting { ProgressView().controlSize(.small) }
                            else { Image(systemName: "arrow.clockwise") }
                        }
                        .frame(width: DesignTokens.spacing_xl).accessibilityHidden(true)
                        Text(isConnecting ? LocalizedStringKey("model.web_host.checking") : LocalizedStringKey("model.web_host.recheck"))
                            .font(.body)
                        Spacer(minLength: 0)
                    }
                    .foregroundStyle(DesignTokens.contentColor)
                } else if isConnecting {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                            .tint(prominent ? DesignTokens.choiceSelectedForegroundColor : nil)
                            .accessibilityHidden(true)
                        Text("model.web_host.checking")
                    }
                } else {
                    Text(paired ? LocalizedStringKey("model.web_host.recheck") : LocalizedStringKey("model.web_host.connect"))
                        .font(prominent ? .headline : .body)
                }
            }
            .frame(maxWidth: embedded || prominent ? .infinity : nil,
                   minHeight: inOverview ? DesignTokens.rowHeightCompact : (embedded || prominent ? 48 : nil))
            .contentShape(Rectangle())
        }
        .disabled(isConnecting)
        .accessibilityIdentifier("model.web_host.connect")
        .accessibilityHint(paired ? Text("model.web_host.saved_token_hint") : Text("model.web_host.connect.accessibility_hint"))

        if inOverview {
            button.buttonStyle(.nolaTactileControl)
        } else if prominent {
            button.buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_md))
        } else if embedded {
            button.buttonStyle(NolaSecondaryButtonStyle())
        } else {
            button
        }
    }

    private enum VerificationStep: String {
        case relay, access, models, save

        var relayFailureMessage: String {
            switch self {
            case .relay: return String(localized: "model.web_host.scan.failed")
            case .access: return String(localized: "model.web_host.scan.access_failed")
            case .models: return String(localized: "model.web_host.scan.models_failed")
            case .save: return String(localized: "model.web_host.error.pairing")
            }
        }
    }

    private func connect() {
        guard !isConnecting else { return }
        errorMessage = nil; verifiedAddress = nil
        let invitation = pendingInvitation
        let usesRelay = invitation != nil || savedRelay != nil
        let setup = invitation == nil ? importedSetup : nil
        let directURL: URL?
        let directToken: String
        if let invitation {
            guard invitation.expiresAt > Date() else {
                errorMessage = IOSMobilePairingFailure.expired.message
                return
            }
            directURL = nil
            directToken = ""
        } else {
            let rawURL = hostURL.trimmingCharacters(in: .whitespacesAndNewlines)
            guard let url = IOSHostConnectionDraftPolicy.endpoint(rawURL) else {
                focusConnectionField(.url); errorMessage = mLoc("model.web_host.invalid_url", "Paste a pairing link or enter the computer’s address starting with HTTP or HTTPS."); return
            }
            guard MobileHostTransportPolicy.allows(url) else {
                focusConnectionField(.url); errorMessage = mLoc("model.web_host.public_http_forbidden", "Public addresses require HTTPS. HTTP works only on this device or a private network."); return
            }
            let tok = IOSHostConnectionDraftPolicy.token(entered: accessToken, for: url, original: pairedHost?.url.absoluteString, loadSaved: { ModelSelectionManager.webHostToken(for: rawURL) })
            guard !tok.isEmpty else {
                if savedRelay != nil { errorMessage = String(localized: "model.host.roster.missing_credentials"); return }
                focusConnectionField(.token); errorMessage = mLoc("model.web_host.missing_token", "Enter the access token for this host."); return
            }
            directURL = url
            directToken = tok
        }
        focusConnectionField(nil)
        let submittedAddress = hostURL, submittedToken = accessToken, attempt = UUID()
        verificationID = attempt
        connectionTask = Task { @MainActor in
            let started = ProcessInfo.processInfo.systemUptime
            var step = VerificationStep.relay
            var provisionalTunnel: NolaRelayTunnelEndpoint?
            defer {
                if let provisionalTunnel { NolaRelayClientTransport.finishVerification(provisionalTunnel, committed: false) }
                if let directURL { NolaTailcatTransport.unregisterTransient(origin: directURL) }
                if verificationID == attempt { verificationID = nil; connectionTask = nil; onVerificationChanged(nil) }
            }
            do {
                try Task.checkCancellation()
                let url: URL
                let token: String
                if let invitation {
                    let tunnel = try await NolaRelayClientTransport.startVerification(pairingURL: invitation.value)
                    provisionalTunnel = tunnel
                    try Task.checkCancellation()
                    url = tunnel.logicalOrigin
                    token = tunnel.localAccessToken
                } else if let directURL {
                    url = directURL
                    token = directToken
                } else { return }
                // The transient port is solely for this probe. Credentials, identity
                // checks and the selected model always use the stable logical URL.
                let probeURL = provisionalTunnel?.localOrigin ?? url
                let draftHostID = directURL.flatMap { endpoint in
                    setup.flatMap { AppleHostConnectionSetup.sameOrigin($0.origin, endpoint) ? $0.hostID : nil }
                        ?? ModelSelectionManager.pairedWebHostIdentity(for: endpoint)
                }
                step = .access
                let probeStart = CFAbsoluteTimeGetCurrent()
                try await WebAgentProvider.validateToken(baseURL: probeURL, token: token, pinnedCertificateSHA256: nil, expectedHostID: draftHostID)
                try Task.checkCancellation()
                let probeMs = max(1, Int(((CFAbsoluteTimeGetCurrent() - probeStart) * 1000.0).rounded()))
                step = .models
                let settings = try await WebAgentProvider.fetchHostAgentSettings(
                    baseURL: probeURL, token: token, modelsOnly: true, expectedHostID: draftHostID, retry: true
                )
                try Task.checkCancellation()
                guard settings.host_identity?.permission_protocol_version == WebAgentProvider.hostPermissionProtocolVersion,
                      let identity = settings.host_identity?.id.trimmingCharacters(in: .whitespacesAndNewlines), !identity.isEmpty else {
                    throw WebHostPairingFailure.unsupportedPermissionProtocol
                }
                if let setup, AppleHostConnectionSetup.sameOrigin(setup.origin, url), setup.hostID != identity { throw WebHostPairingFailure.identityChanged }
                guard verificationID == attempt, hostURL == submittedAddress, accessToken == submittedToken else { return }
                step = .save
                try ModelSelectionManager.saveVerifiedHostPairing(identity, token: token, for: url, invitation: invitation?.value)
                if let tunnel = provisionalTunnel {
                    NolaRelayClientTransport.finishVerification(tunnel, committed: true)
                    provisionalTunnel = nil
                } else if !AppleHostConnectionSetup.isRelayLogicalOrigin(url) {
                    NolaTailcatTransport.register(baseURL: url, token: token, hostID: identity, certificatePin: nil)
                }
                let savedBaseURLString = url.absoluteString
                let upserted = IOSPairedHostRoster.upsertHost(hostID: identity, displayName: settings.host_identity?.effectiveDisplayName, baseURLString: savedBaseURLString,
                    tlsCertificateSHA256: nil, lastWorkspaceRoot: settings.effectiveWorkspaceRoot, lastModelNames: settings.model_profiles.filter(\.enabled).map(\.displayName), makeActive: true)
                IOSPairedHostRoster.updateProbeResult(id: upserted.id, latencyMs: probeMs, isReachable: true, transport: IOSPairedHostRoster.transportLabel(for: url))
                reloadRoster()
                let model = ModelSelectionManager.webBackendModel(baseURL: savedBaseURLString, pinnedCertificateSHA256: nil)
                hostURL = savedBaseURLString; accessToken = ""; focusConnectionField(nil); hasEditedHostURL = false; verifiedAddress = savedBaseURLString
                showingPairingMethods = false
                manualExpanded = false
                pendingInvitation = nil; importedSetup = nil
                onConnected(model, identity)
                if !embedded { dismiss() }
            } catch {
                guard !Task.isCancelled else { return }
                if usesRelay {
                    // Keep invitation URLs and dynamic error descriptions out of diagnostics.
                    enum FailureKind: String { case runtime, pairing, network, decoding, other }
                    let kind: FailureKind
                    switch error {
                    case is IOSApplicationRuntimeError: kind = .runtime
                    case is WebHostPairingFailure: kind = .pairing
                    case is URLError, NolaError.llm(.network): kind = .network
                    case is DecodingError: kind = .decoding
                    default: kind = .other
                    }
                    Logger.shared.log(
                        .warn,
                        "ModelsView",
                        "Relay host verification failed",
                        metadata: [
                            "phase": step.rawValue,
                            "durationMs": String(Int((ProcessInfo.processInfo.systemUptime - started) * 1000)),
                            "kind": kind.rawValue,
                            "errorCode": String((error as NSError).code)
                        ]
                    )
                }
                errorMessage = usesRelay && !(error is WebHostPairingFailure)
                    ? step.relayFailureMessage : webHostPairingErrorMessage(error)
            }
        }
        onVerificationChanged(connectionTask)
    }

}

/// A model check uses the selected profile's saved parameters without
/// changing the shared chat provider or creating a user conversation.
struct IOSModelInferenceTestView: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    let model: ModelInfo
    @State private var prompt = mLoc("model.test.default_prompt", "Explain what Nola can do in three concise bullet points.")
    @State private var output = ""
    @State private var errorMessage: String?
    @State private var isRunning = false
    @State private var startedAt: Date?
    @State private var firstTokenLatency: TimeInterval?
    @State private var totalDuration: TimeInterval?
    @State private var runTask: Task<Void, Never>?
    @State private var runGeneration = 0
    @State private var showParameters = false

    var body: some View {
        NolaPage {
            NolaPageHeader(icon: "gauge.with.dots.needle.67percent", title: mLoc("model.test.title", "Test model"), subtitle: model.name)
            NolaCard {
                NolaSectionTitle(icon: "bubble.left", title: mLoc("model.test.prompt", "Test prompt"))
                TextEditor(text: $prompt).frame(minHeight: 140).padding(DesignTokens.spacing_sm).scrollContentBackground(.hidden)
                    .background(DesignTokens.secondaryBackgroundColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                    .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1) }
                    .accessibilityIdentifier("model.test.prompt")
                HStack {
                    Button(mLoc("model.center.parameters", "Parameters")) { showParameters = true }.buttonStyle(NolaSecondaryButtonStyle())
                    Spacer()
                    Button { isRunning ? stop() : run() } label: {
                        Text(isRunning ? mLoc("model.test.stop", "Stop") : mLoc("model.test.run", "Run"))
                            .font(.subheadline.weight(.semibold)).padding(.horizontal, DesignTokens.spacing_lg)
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_md))
                    .disabled(!isRunning && prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            NolaCard {
                NolaSectionTitle(icon: "stopwatch", title: mLoc("model.test.metrics", "Metrics"))
                metric(mLoc("model.test.first_token", "First token"), firstTokenLatency)
                metric(mLoc("model.test.total_time", "Total time"), totalDuration)
                HStack { Text(mLoc("model.test.characters", "Characters")); Spacer(); Text(output.count.formatted()).monospacedDigit() }
            }
            NolaCard {
                HStack {
                    NolaSectionTitle(icon: "text.bubble", title: mLoc("model.test.output", "Output"))
                    Spacer()
                    if isRunning { ProgressView().controlSize(.small) }
                }
                if let errorMessage { Text(errorMessage).foregroundStyle(DesignTokens.dangerColor).textSelection(.enabled) }
                if output.isEmpty { Text(mLoc("model.test.empty", "Run a model test to inspect its response here.")).foregroundStyle(.secondary) }
                else { ChatSmoothStreamingMarkdownView(content: output, isStreaming: isRunning).textSelection(.enabled) }
            }
        }
        .navigationTitle(model.name).navigationBarTitleDisplayMode(.inline)
        .toolbar { ToolbarItem(placement: .topBarTrailing) { Button(mLoc("model.test.close", "Close")) { dismiss() } } }
        .navigationDestination(isPresented: $showParameters) { ModelParametersView(modelID: model.id, displayName: model.name, isLocal: model.isLocal) }
        .onDisappear { stop() }
    }

    private func metric(_ label: String, _ value: TimeInterval?) -> some View {
        HStack { Text(label); Spacer(); Text(value.map { String(format: "%.2f s", $0) } ?? "—").monospacedDigit() }
    }

    private func run() {
        let text = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        stop(); runGeneration += 1
        let generation = runGeneration, start = Date()
        output = ""; errorMessage = nil; firstTokenLatency = nil; totalDuration = nil; startedAt = start; isRunning = true
        runTask = Task { @MainActor in
            do {
                let parameters = ModelParametersStore.shared.loadParameters(for: model.id, isLocal: model.isLocal)
                let stream: AsyncThrowingStream<String, Error>
                if model.isLocal {
                    let downloaded = ModelDownloader.ModelType(rawValue: model.id).map { container.modelDownloader.isModelDownloaded($0) } ?? false
                    guard let local = IOSModelInferenceTestRoute.localRuntimeModel(model, downloaded: downloaded) else { throw NolaError.llm(.notConfigured) }
                    try await MLXService.shared.start(model: local); try Task.checkCancellation()
                    stream = try await MLXService.shared.generate(
                        prompt: text, systemPrompt: parameters.customSystemPrompt.isEmpty ? nil : parameters.customSystemPrompt,
                        model: local, temperature: Float(parameters.temperature), maxTokens: parameters.maxOutputTokens,
                        topP: Float(parameters.topP), topK: parameters.topK, enableThinking: parameters.showThinking,
                        repetitionPenalty: Float(LocalSamplingSettings(parameters: parameters).repetitionPenalty), maxContextTokens: parameters.maxContextLength, seed: parameters.seed
                    )
                } else {
                    let config = try IOSModelInferenceTestRoute.cloudConfiguration(model, parameters: parameters, using: container.applicationRuntime)
                    stream = OpenAIProvider(config: config, application: container.applicationRuntime)
                        .generateSummaryStream(input: try IOSModelInferenceTestRoute.cloudInput(configuration: config, parameters: parameters, message: text))
                }
                for try await chunk in stream {
                    try Task.checkCancellation()
                    guard generation == runGeneration else { return }
                    if !chunk.isEmpty && firstTokenLatency == nil { firstTokenLatency = Date().timeIntervalSince(start) }
                    output += chunk
                }
            } catch is CancellationError {}
            catch { if generation == runGeneration { errorMessage = error.localizedDescription } }
            guard generation == runGeneration else { return }
            totalDuration = Date().timeIntervalSince(start); isRunning = false; runTask = nil
        }
    }

    private func stop() {
        runGeneration += 1; runTask?.cancel(); runTask = nil
        if isRunning, let startedAt { totalDuration = Date().timeIntervalSince(startedAt) }
        isRunning = false
    }
}

enum IOSModelInferenceTestRoute {
    @MainActor
    static func cloudConfiguration(_ model: ModelInfo, parameters: ModelParameters,
        using runtime: IOSApplicationRuntime) throws -> OpenAIProvider.Config {
        let resolved = try ModelSelectionManager.resolvedCloudProfileForRun(model, using: runtime, parameters: parameters)
        return try IOSConversationRunConfiguration.directCloudProviderConfig(profile: resolved, parameters: parameters)
    }

    /// Validate the tools/reasoning wire combination without exposing or
    /// executing any real tool. A model test must not pass a text-only request
    /// while the same configuration fails as soon as chat advertises tools.
    static func cloudInput(configuration: OpenAIProvider.Config, parameters: ModelParameters, message: String) throws -> ModelInput {
        var envelope: [String: Any] = ["system_prompt": parameters.customSystemPrompt.isEmpty ? try PromptTemplates.chatSystem : parameters.customSystemPrompt,
            "messages": [["role": "user", "content": message]], "tools": []]
        if configuration.executionCapabilities.toolCalls {
            envelope["tools"] = [["type": "function", "function": ["name": "nola_connection_check",
                "description": "Connection compatibility check. This function must never be called.",
                "parameters": ["type": "object", "properties": [:], "additionalProperties": false] as [String: Any]] as [String: Any]]]
            envelope["tool_choice"] = "none"
        }
        return ModelInput(dateRange: .init(start: "", end: ""), candidates: [], userPrefs: [
            "prepared_core_payload": "true",
            "prepared_core_payload_json": String(decoding: try JSONSerialization.data(withJSONObject: envelope), as: UTF8.self),
            "enable_thinking": parameters.showThinking ? "true" : "false",
        ])
    }

    static func localRuntimeModel(_ model: ModelInfo, downloaded: Bool) -> LMModel? {
        guard model.isLocal, downloaded else { return nil }
        return MLXService.availableModels.first { $0.id == model.id || $0.name == model.id }
    }
}


func iosTransportTitle(_ transport: String) -> String {
    switch transport {
    case "Relay E2EE": String(localized: "model.host.transport.relay")
    case "Tailcat": String(localized: "model.host.transport.tailcat")
    case "LAN": String(localized: "model.host.transport.lan")
    case "Direct": String(localized: "model.host.transport.direct")
    default: transport
    }
}

func webHostPairingErrorMessage(_ error: Error) -> String {
    if let tailcatMessage = NolaTailcatTransport.userFacingErrorMessage(for: error) { return tailcatMessage }
    if case let NolaError.llm(.network(underlying)) = error, (underlying as NSError).domain == "WebAgentProviderTailcat" { return underlying.localizedDescription }
    switch error {
    case WebHostPairingFailure.unsupportedPermissionProtocol: return mLoc("model.web_host.error.protocol", "The permission protocol on this computer is incompatible. Update Nola on the computer and try again.")
    case WebHostPairingFailure.identityChanged: return mLoc("model.web_host.error.identity_changed", "This address now points to a different computer. Check its identity before forgetting the old pairing and reconnecting.")
    case WebHostPairingFailure.secureStorageFailed: return mLoc("model.web_host.error.secure_storage", "The access token could not be stored securely on this device.")
    case WebHostPairingFailure.identityStorageFailed: return mLoc("model.web_host.error.pairing", "Couldn’t save this computer’s identity. Try again.")
    case WebHostPairingFailure.rollbackFailed: return NSLocalizedString("model.web_host.error.rollback", comment: "Pairing rollback failed")
    default: break
    }
    if let urlError = error as? URLError {
        switch urlError.code {
        case .timedOut: return mLoc("model.web_host.error.timeout", "The computer didn’t respond in time. On the computer, open Nola and check the sharing settings under Connections.")
        case .cannotConnectToHost, .cannotFindHost, .dnsLookupFailed, .networkConnectionLost, .notConnectedToInternet:
            return mLoc("model.web_host.error.unreachable", "Can’t reach the computer. Check the address and network, and make sure Nola is running on the computer.")
        default: break
        }
    }
    let description = error.localizedDescription.lowercased()
    if description.contains("401") || description.contains("403") || description.contains("unauthorized") {
        return mLoc("model.web_host.error.unauthorized", "The access token was rejected. Copy the current token from Nola on the computer and try again.")
    }
    return mLoc("model.web_host.error.generic", "Couldn’t verify this computer. Check the connection details and try again.")
}

nonisolated struct IOSChatGPTPlanStatus: Decodable, Equatable, Sendable {
    let state: String
    let attemptId: String?
    private(set) var authorizationUrl: String?
    let account: String?
    let error: String?
    let models: [IOSChatGPTPlanModel]?

    struct AuthorizationPage: Identifiable {
        let id: String
        let url: URL
    }

    var authorizationPage: AuthorizationPage? {
        guard state == "pending", let attemptId, !attemptId.isEmpty,
              let authorizationUrl, let url = URL(string: authorizationUrl),
              url.scheme == "https", url.host == "auth.openai.com",
              url.port == nil || url.port == 443, url.user == nil, url.password == nil,
              url.fragment == nil, url.path == "/oauth/authorize" || url.path == "/api/accounts/authorize"
        else { return nil }
        return AuthorizationPage(id: attemptId, url: url)
    }

    // Core deliberately only supplies the authorization URL at start.
    func preservingAuthorization(from previous: Self?) -> Self {
        var next = self
        if state != "pending" { next.authorizationUrl = nil }
        else if authorizationUrl == nil, let attemptId, attemptId == previous?.attemptId {
            next.authorizationUrl = previous?.authorizationUrl
        }
        return next
    }

    @MainActor var failureMessage: String? {
        switch error {
        case nil, "", "authorization_cancelled": return nil
        case "invalid_token_response", "invalid_identity":
            return mLoc("model.chatgpt.invalid", "Couldn’t verify the sign-in details from ChatGPT. Please sign in again.")
        case "authorization_expired", "authorization_declined":
            return mLoc("model.chatgpt.incomplete", "ChatGPT authorization didn’t finish. Please sign in again.")
        default: return Self.requestFailed
        }
    }

    @MainActor static var requestFailed: String {
        mLoc("model.chatgpt.failed", "Couldn’t complete the ChatGPT account request. Please try again later.")
    }
}

struct IOSChatGPTAccountCard: View {
    let runtime: IOSApplicationRuntime
    let selectedModelID: String?
    let onSelectModel: (ModelInfo) -> Void
    var onDisconnected: () -> Void = {}

    @State private var status: IOSChatGPTPlanStatus?
    @State private var isBusy = false
    @State private var errorMessage: String?
    @State private var revision = 0
    @State private var browser: IOSChatGPTPlanStatus.AuthorizationPage?
    @State private var showsPlanModels = false

    init(runtime: IOSApplicationRuntime, selectedModelID: String?, onSelectModel: @escaping (ModelInfo) -> Void, onDisconnected: @escaping () -> Void = {}) {
        self.runtime = runtime; self.selectedModelID = selectedModelID; self.onSelectModel = onSelectModel; self.onDisconnected = onDisconnected
        _status = State(initialValue: IOSModelsViewCache.chatGPTStatus)
    }

    private var accountSummary: some View {
        NolaSetupLabel(
            icon: "person.crop.circle",
            title: showsAccountDetails
                ? String(localized: "model.chatgpt.account") : String(localized: "model.chatgpt.sign_in_button"),
            detail: subtitleText
        ) {
            if isBusy || status?.state == "pending" {
                ProgressView().controlSize(.small)
            } else if status?.state == "connected" {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(DesignTokens.successColor)
            } else {
                Image(systemName: "chevron.forward").accessibilityHidden(true)
            }
        }
    }

    @ViewBuilder private var authorizationActions: some View {
        if let page = status?.authorizationPage {
            Button { browser = page } label: {
                Label("model.chatgpt.reopen", systemImage: "safari")
            }
            .buttonStyle(NolaSecondaryButtonStyle())
            .accessibilityIdentifier("models.chatgpt.reopen")
        }
        Button("common.cancel") { runPlanAction("cancel") }
            .buttonStyle(NolaPressableButtonStyle())
            .foregroundStyle(DesignTokens.contentColor)
            .accessibilityIdentifier("models.chatgpt.cancel")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: DesignTokens.spacing_md) {
            if showsAccountDetails { accountSummary }
            switch status?.state {
            case "pending":
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: DesignTokens.spacing_lg) { authorizationActions }
                        .fixedSize(horizontal: true, vertical: false)
                    VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) { authorizationActions }
                }
                .font(.subheadline.weight(.semibold))
                .disabled(isBusy)
            case "connected":
                let planModels = status?.models ?? []
                let activePlanModel = planModels.first(where: { $0.id == selectedModelID })
                Button {
                    withAnimation(DesignTokens.disclosureAnimation) {
                        showsPlanModels.toggle()
                    }
                } label: {
                    HStack(spacing: 10) {
                        Text(String.localizedStringWithFormat(
                            NSLocalizedString("model.chatgpt.models_count", value: "Models (%lld)", comment: "Collapsible ChatGPT account models count"),
                            Int64(planModels.count)
                        ))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                        if let activePlanModel, !showsPlanModels {
                            Text(verbatim: activePlanModel.name)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(DesignTokens.primaryColor)
                                .lineLimit(1)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(DesignTokens.primaryColor.opacity(0.12), in: Capsule())
                        }
                        Spacer(minLength: 4)
                        Image(systemName: "chevron.down")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .rotationEffect(.degrees(showsPlanModels ? 180 : 0))
                            .accessibilityHidden(true)
                    }
                    .padding(.horizontal, 12)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("models.chatgpt.models.toggle")
                .accessibilityValue(showsPlanModels ? Text("Expanded") : Text("Collapsed"))

                if showsPlanModels {
                    VStack(alignment: .leading, spacing: DesignTokens.spacing_md) {
                        if !planModels.isEmpty {
                            VStack(spacing: 6) {
                                ForEach(planModels) { item in
                                    let isCurrent = selectedModelID == item.id
                                    Button {
                                        guard let model = item.modelInfo else {
                                            errorMessage = IOSChatGPTPlanError.unavailable.localizedDescription
                                            return
                                        }
                                        onSelectModel(model)
                                    } label: {
                                        HStack(spacing: 10) {
                                            Text(verbatim: item.name).font(.subheadline.weight(isCurrent ? .semibold : .medium)).foregroundStyle(DesignTokens.contentColor).multilineTextAlignment(.leading)
                                            Spacer()
                                            if isCurrent { Image(systemName: "checkmark.circle.fill").foregroundStyle(DesignTokens.contentColor) }
                                            else { Text(mLoc("model.center.use", "Use")).font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.contentColor) }
                                        }
                                        .padding(.horizontal, 12).padding(.vertical, 9)
                                        .frame(minHeight: DesignTokens.rowHeightCompact).contentShape(Rectangle())
                                        .background(isCurrent ? DesignTokens.accentSubtleColor : DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                        }
                        HStack(spacing: 10) {
                            Button { runPlanAction("refresh-models") } label: { Text(mLoc("model.chatgpt.refresh", "Refresh models")).font(.subheadline.weight(.medium)).frame(maxWidth: .infinity) }
                                .buttonStyle(NolaSecondaryButtonStyle()).disabled(isBusy)
                            Button(role: .destructive) { runPlanAction("disconnect") } label: { Text(mLoc("model.chatgpt.sign_out", "Sign Out")).font(.subheadline.weight(.medium)).frame(maxWidth: .infinity) }
                                .buttonStyle(NolaSecondaryButtonStyle()).disabled(isBusy)
                        }
                    }
                    .nolaDisclosureTransition()
                }
            default:
                Button { runPlanAction("start") } label: {
                    accountSummary.padding(DesignTokens.spacing_lg).contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileCard).disabled(isBusy)
                .accessibilityIdentifier("models.chatgpt.sign_in")
            }
            if let errorMessage, !errorMessage.isEmpty {
                Text(verbatim: errorMessage).font(.subheadline)
                    .foregroundStyle(DesignTokens.dangerColor)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, showsAccountDetails ? 0 : DesignTokens.spacing_lg)
                    .padding(.bottom, showsAccountDetails ? 0 : DesignTokens.spacing_lg)
            }
        }
        .padding(showsAccountDetails ? DesignTokens.spacing_lg : 0)
        .frame(maxWidth: .infinity, alignment: .leading)
        .animation(DesignTokens.revealAnimation, value: status?.state)
        .task(id: revision) { await observeStatus(revision) }
        .sheet(item: $browser) { page in
            // Keep the app active while Core listens for the loopback callback.
            IOSSafariBrowser(url: page.url) { browser = nil }.ignoresSafeArea()
        }
    }

    private var showsAccountDetails: Bool { status?.state == "connected" || status?.state == "pending" }

    private var subtitleText: String? {
        if status?.state == "pending" { return String(localized: "model.chatgpt.pending") }
        if status?.state == "connected" {
            guard let account = status?.account, !account.isEmpty else { return nil }
            return account
        }
        return String(localized: "model.chatgpt.subtitle")
    }

    private func apply(_ response: IOSChatGPTPlanStatus) {
        let next = response.preservingAuthorization(from: status)
        if browser?.id != next.attemptId { browser = nil }
        status = next
        IOSModelsViewCache.chatGPTStatus = next
        errorMessage = next.failureMessage
    }

    private func observeStatus(_ expected: Int) async {
        let rt = runtime
        var failures = 0
        // Only Core decides when a pending attempt expires. A user action
        // invalidates any in-flight status read, even across a suspension.
        while !Task.isCancelled && !isBusy && revision == expected {
            do {
                let next = try await Task.detached(priority: .utility) { try rt.chatgptPlanStatus() }.value
                guard !Task.isCancelled, !isBusy, revision == expected else { return }
                apply(next)
                guard next.state == "pending" else { return }
                failures = 0
            } catch {
                guard !Task.isCancelled, !isBusy, revision == expected else { return }
                failures += 1
                if failures >= 3 || status?.state != "pending" {
                    errorMessage = IOSChatGPTPlanStatus.requestFailed
                    return
                }
            }
            try? await Task.sleep(for: .seconds(1))
        }
    }

    private func runPlanAction(_ action: String) {
        guard !isBusy else { return }
        isBusy = true
        errorMessage = nil
        let rt = runtime
        let id = action == "cancel" ? status?.attemptId : nil
        revision &+= 1
        Task {
            defer { isBusy = false }
            do {
                let next = try await Task.detached(priority: .userInitiated) {
                    try rt.chatgptPlanAction(action, attemptId: id)
                }.value
                apply(next)
                if action == "disconnect" { onDisconnected() }
                if action == "start" { browser = next.authorizationPage }
                if next.state == "pending" { revision &+= 1 }
            } catch {
                errorMessage = IOSChatGPTPlanStatus.requestFailed
            }
        }
    }
}

#Preview {
    ModelsView()
        .environmentObject(ServiceContainer())
}

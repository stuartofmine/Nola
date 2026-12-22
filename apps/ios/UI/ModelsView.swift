// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ModelsView logic in the iOS UI layer.
// - Interfaces:
//   - ModelsView
// - APIs:
//   - none
//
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

struct ModelsView: View {
    @Environment(\.dismiss) private var dismiss
    @State private var sourceTab = 0
    var ownsNavigationStack = true
    var onConfigured: ((ModelInfo) -> Void)? = nil
    @EnvironmentObject var container: ServiceContainer
    @Environment(\.openURL) private var openURL
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.layoutDirection) private var layoutDirection
    @Environment(\.colorScheme) private var colorScheme

    @State private var apiDraft = IOSModelSetupDraft()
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
    @State private var protocolTarget: ModelInfo? = nil
    @State private var refreshCatalogOnOpen = false
    @State private var capabilityTarget: ModelInfo? = nil
    @State private var modelTestTarget: ModelInfo? = nil
    @State private var deleteTarget: ModelInfo? = nil
    @State private var showsConfiguredModels = true
    @State private var localRuntime = MLXService.shared
    @State private var runtimeError: String?
    @State private var runtimeErrorTitle: String?
    @State private var statusMessage: String?
    @State private var statusIsError = false
    @State private var hostAgentSettings: WebAgentProvider.HostAgentSettings?
    @State private var hostPairingRevision = 0
    @State private var isOpeningHostManagement = false
    @State private var hostSheetInitialTab: IOSHostWorkspacePickerSheet.Tab? = nil
    @State private var activeHostModelOverride: String? = nil

    init(ownsNavigationStack: Bool = true, onConfigured: ((ModelInfo) -> Void)? = nil) {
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
            HStack(spacing: 3) {
                sourceTabButton(0, title: mLoc("model.setup.service", "Service address"))
                sourceTabButton(1, title: mLoc("model.center.local_models", "Local models"))
                sourceTabButton(2, title: mLoc("model.center.host_models", "Host"))
            }
            .padding(3)
            .background(Capsule().fill(DesignTokens.rowFillColor).overlay { Capsule().strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75) })
            .padding(.horizontal, 16).padding(.top, 8).padding(.bottom, 10)
            .overlay(alignment: .bottom) { Rectangle().fill(DesignTokens.hairlineBorderColor(for: colorScheme)).frame(height: 0.5) }
            Group {
                switch sourceTab {
                case 0: apiContent
                case 1:
                    ModelDownloadView(embedded: true) { model in select(model); reloadModels() }.environmentObject(container)
                default:
                    WebHostConfigurationView(
                        existingModel: hostModels.first, embedded: true, presentsPasteControl: sourceTab == 2,
                        activeHostSettings: hostAgentSettings,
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
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .navigationTitle(L10n.modelsTitle).navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(DesignTokens.backgroundColor, for: .navigationBar).toolbarBackground(.visible, for: .navigationBar)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button {
                    if let hostVerificationTask { hostVerificationTask.cancel() }
                    else if hasDraft { confirmsDiscard = true }
                    else { dismiss() }
                } label: {
                    if hostIsConnecting { Text(NSLocalizedString("model.web_host.cancel_verification", comment: "")) }
                    else if ownsNavigationStack { Text(L10n.close) }
                    else { Image(systemName: "chevron.backward").accessibilityLabel(L10n.back) }
                }
                .accessibilityIdentifier(hostIsConnecting ? "model.web_host.cancel_verification" : "model.setup.close")
            }
        }
        .navigationBarBackButtonHidden(!ownsNavigationStack)
        .background { if !ownsNavigationStack { ChatNavigationGestureBridge(isEnabled: !hasDraft && !hostIsConnecting).frame(width: 0, height: 0) } }
        .interactiveDismissDisabled(hasDraft || hostIsConnecting)
        .alert(mLoc("model.setup.discard_title", "Discard unsaved changes?"), isPresented: $confirmsDiscard) {
            Button(mLoc("model.setup.discard", "Discard changes"), role: .destructive) { dismiss() }.accessibilityIdentifier("model.setup.discard")
            Button(mLoc("model.setup.keep_editing", "Keep editing"), role: .cancel) {}.accessibilityIdentifier("model.setup.keep_editing")
        }
        .task { await reloadModelsAsync() }
        .task(id: [hostModels.first?.baseURL ?? "", String(hostPairingRevision)]) { await refreshHostAgentSettings() }
        .sheet(item: $hostSheetInitialTab) { initialTab in
            if let model = hostModels.first, let connection = model.pairedHostConnection {
                let convID = (container.chatManager.currentConversationId ?? container.chatManager.ensureCurrentConversation())?.uuidString ?? ""
                let rosterProfile = IOSPairedHostRoster.profile(forBaseURL: connection.baseURL.absoluteString)
                let hostName = rosterProfile?.displayName ?? hostAgentSettings?.host_identity?.effectiveDisplayName ?? connection.baseURL.host ?? connection.baseURL.absoluteString
                IOSHostWorkspacePickerSheet(
                    hostDisplayName: hostName, isHostOnline: hostAgentSettings != nil,
                    baseURL: connection.baseURL, token: connection.token, pinnedCertificateSHA256: model.tlsCertificateSHA256,
                    conversationId: convID,
                    currentWorkspaceRoot: hostAgentSettings?.effectiveWorkspaceRoot ?? rosterProfile?.lastWorkspaceRoot,
                    isScratchWorkspace: hostAgentSettings?.is_scratch_workspace ?? false,
                    hostModels: hostAgentSettings?.model_profiles.filter(\.enabled) ?? [],
                    defaultModelProfileID: hostAgentSettings?.defaultModelProfileID, defaultModelID: hostAgentSettings?.defaultModelID,
                    currentModelOverride: activeHostModelOverride, initialTab: initialTab,
                    onWorkspaceUpdated: { newPath, _ in
                        IOSPairedHostRoster.updateMetadata(hostID: connection.hostID, baseURLString: connection.baseURL.absoluteString, workspaceRoot: newPath)
                        hostPairingRevision += 1
                    },
                    onModelUpdated: { _, resolvedOverride in activeHostModelOverride = resolvedOverride }
                )
            }
        }
    }

    private func handlePairingForgotten(_ forgottenURL: URL) {
        IOSPairedHostRoster.removeHost(forBaseURL: forgottenURL, forgetCredentials: false)
        hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil; hostPairingRevision += 1
        NolaTailcatTransport.unregister(baseURL: forgottenURL); NolaTailcatTransport.unregisterTransient(origin: forgottenURL)
        let normalizedTarget = forgottenURL.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased()
        let matchesTarget: (ModelInfo) -> Bool = { m in
            guard m.isWebBackend, let raw = m.baseURL else { return false }
            return raw.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased() == normalizedTarget
        }
        let matchingModels = models.filter(matchesTarget)
        for model in matchingModels { ModelSelectionManager.removeModel(model) }
        if let current = container.chatManager.selectedModelInfo, matchesTarget(current) {
            clearSelectedModelState(stopLocal: false)
        } else if !matchingModels.isEmpty {
            container.reconfigureIfPossible(selectedModel: nil)
        }
        reloadModels()
    }

    private func handleSwitchHost(_ profile: IOSPairedHostProfile) {
        guard IOSPairedHostRoster.hasCredentials(for: profile) else {
            statusIsError = true; statusMessage = mLoc("model.host.roster.missing_credentials", "Saved credentials for this host were not found. Re-enter its access token to reconnect.")
            return
        }
        _ = IOSPairedHostRoster.setActiveHost(id: profile.id)
        let switchedModel = ModelSelectionManager.webBackendModel(baseURL: profile.baseURLString, pinnedCertificateSHA256: profile.tlsCertificateSHA256)
        hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil; hostPairingRevision += 1
        select(switchedModel); reloadModels()
    }

    private func clearSelectedModelState(stopLocal: Bool) {
        if stopLocal { MLXService.shared.stop(); container.useLocalModel = false }
        container.chatManager.selectedModelInfo = nil; container.configurationModel = nil
        ModelSelectionManager.clearSelectedModel(); selectedModel = nil; IOSModelsViewCache.selectedModel = nil
        container.reconfigureIfPossible(selectedModel: nil)
    }

    private func sourceTabButton(_ value: Int, title: String) -> some View {
        let isSelected = sourceTab == value
        return Button { withAnimation(.snappy(duration: 0.22)) { sourceTab = value } } label: {
            Text(title)
                .font(.system(size: 13.5, weight: isSelected ? .semibold : .medium))
                .foregroundStyle(isSelected ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
                .lineLimit(1).minimumScaleFactor(0.85).frame(maxWidth: .infinity, minHeight: 38)
                .background {
                    if isSelected {
                        Capsule().fill(colorScheme == .dark ? Color.white.opacity(0.11) : DesignTokens.surfaceColor)
                            .overlay { Capsule().strokeBorder(colorScheme == .dark ? Color.white.opacity(0.10) : DesignTokens.borderColor, lineWidth: 0.5) }
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("model.setup.source.\(value)").accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private var apiContent: some View {
        NolaPage {
            IOSChatGPTAccountCard(runtime: container.applicationRuntime, selectedModelID: selectedModel?.id, onSelectModel: { select($0) })
            IOSModelSetupForm(service: IOSModelConnectionService(application: container.applicationRuntime), draft: $apiDraft) { model in
                container.chatManager.selectModel(model, persistAsDefault: false)
                reloadModels(); showsConfiguredModels = true; statusIsError = false
                statusMessage = mLoc("model.setup.saved", "Saved and set as default · not tested")
                onConfigured?(model)
            }
            if let statusMessage, !statusMessage.isEmpty { statusBanner(statusMessage, isError: statusIsError) }
            if let messaging = hostAgentSettings?.messaging { hostMessagingCard(messaging) }
            IOSSubagentRoutingSection(runtime: container.applicationRuntime, models: models)
            if !models.isEmpty {
                DisclosureGroup(isExpanded: $showsConfiguredModels) {
                    modelListSection(title: mLoc("model.center.local_models", "Local models"), items: localModels)
                    modelListSection(title: mLoc("model.center.cloud_models", "Cloud models"), items: cloudModels)
                    modelListSection(title: mLoc("model.center.host_models", "Host"), items: hostModels)
                } label: {
                    Text(mLoc("model.setup.configured", "Configured models")).font(.headline).frame(minHeight: 44)
                }
                .disclosureGroupStyle(NolaRowDisclosureStyle())
            }
        }
        .navigationTitle(L10n.modelsTitle)
        .onReceive(container.chatManager.$selectedModelInfo) { selectedModel = $0; IOSModelsViewCache.selectedModel = $0 }
        .onReceive(container.modelDownloader.$downloadedModels) { _ in reloadModels() }
        .sheet(item: $parameterTarget) { model in NavigationStack { ModelParametersView(modelID: model.id, displayName: model.name, isLocal: model.isLocal) } }
        .sheet(item: $protocolTarget) { model in
            NavigationStack {
                IOSModelProtocolEditor(model: model, service: IOSModelConnectionService(application: container.applicationRuntime), refreshOnOpen: refreshCatalogOnOpen) { configured in
                    container.chatManager.selectModel(configured); reloadModels(); onConfigured?(configured)
                }
            }
        }
        .sheet(item: $capabilityTarget) { model in
            NavigationStack {
                IOSModelExecutionCapabilitiesView(model: model) { capabilities in
                    let updated = try ModelSelectionManager.updateExecutionCapabilities(for: model, to: capabilities)
                    if isSelected(model) { container.chatManager.selectModel(updated); selectedModel = updated }
                    reloadModels()
                }
            }
        }
        .sheet(item: $modelTestTarget) { model in NavigationStack { IOSModelInferenceTestView(model: model).environmentObject(container) } }
        .alert(runtimeErrorTitle ?? mLoc("model.center.runtime_error.title", "Local model could not start"),
               isPresented: Binding(get: { runtimeError != nil }, set: { if !$0 { runtimeError = nil; runtimeErrorTitle = nil } })) {
            Button(L10n.ok, role: .cancel) { runtimeError = nil; runtimeErrorTitle = nil }
        } message: { Text(runtimeError ?? "") }
        .confirmationDialog(mLoc("model.delete.title", "Delete Model?"), isPresented: optionalPresented($deleteTarget), titleVisibility: .visible) {
            Button(L10n.modelDeleteConfirm, role: .destructive) { if let target = deleteTarget { deleteConfiguredModel(target) }; deleteTarget = nil }
            Button(L10n.cancel, role: .cancel) { deleteTarget = nil }
        } message: { if let target = deleteTarget { Text(target.name) } }
    }

    private func hostMessagingCard(_ messaging: WebAgentProvider.HostAgentSettings.Messaging) -> some View {
        let connected = messaging.channels.filter { $0.enabled && $0.state == "connected" }.count
        return NolaCard {
            HStack(alignment: .top, spacing: DesignTokens.spacing_sm) {
                NolaIconBadge(icon: "message.badge.waveform", tint: messaging.worker.enabled ? DesignTokens.successColor : .secondary, size: DesignTokens.iconBadgeSizeSmall)
                    .accessibilityIdentifier("model.host.messaging.card")
                VStack(alignment: .leading, spacing: 5) {
                    HStack(spacing: 6) {
                        Text(mLoc("model.host.messaging.title", "Messaging channels")).font(.subheadline.weight(.semibold))
                        if let connection = hostModels.first?.pairedHostConnection { iosTransportModeBadge(for: connection.baseURL) }
                    }
                    Text(mFmt("model.host.messaging.summary", "%lld connected of %lld · background worker %@", Int64(connected), Int64(messaging.channels.count),
                              messaging.worker.enabled ? mLoc("model.host.messaging.running", "running") : mLoc("model.host.messaging.stopped", "stopped")))
                        .font(.caption).foregroundStyle(.secondary)
                    Text(mLoc("model.host.messaging.providers", "Telegram · WhatsApp · WeChat Official Account · WeCom"))
                        .font(.caption2.weight(.medium)).foregroundStyle(DesignTokens.primaryColor)
                }
                Spacer(minLength: 0)
                if let model = hostModels.first, model.pairedHostConnection != nil, messaging.management_path != nil {
                    Button(mLoc("model.host.messaging.manage", "Manage on Host")) { Task { await openHostMessagingManagement(messaging, model: model) } }
                        .accessibilityIdentifier("model.host.messaging.manage").buttonStyle(NolaSecondaryButtonStyle())
                        .disabled(isOpeningHostManagement).overlay { if isOpeningHostManagement { ProgressView().controlSize(.small) } }
                }
            }
        }
    }

    @MainActor
    private func openHostMessagingManagement(_ messaging: WebAgentProvider.HostAgentSettings.Messaging, model: ModelInfo) async {
        guard let connection = model.pairedHostConnection else { return }
        isOpeningHostManagement = true; defer { isOpeningHostManagement = false }
        do {
            let url = try await WebAgentProvider.requestWebManagementURL(baseURL: connection.baseURL, token: connection.token, target: messaging.management_path ?? "/settings#channels", pinnedCertificateSHA256: model.tlsCertificateSHA256)
            openURL(url)
        } catch { statusIsError = true; statusMessage = error.localizedDescription }
    }

    @MainActor
    private func refreshHostAgentSettings() async {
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
                hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil; statusIsError = true
                statusMessage = mLoc("model.host.identity_changed", "The connected host identity changed. Forget the existing pairing before reconnecting.")
                return
            }
            hostAgentSettings = settings; IOSModelsViewCache.hostAgentSettings = settings
            IOSPairedHostRoster.updateMetadata(hostID: connection.hostID, baseURLString: connection.baseURL.absoluteString,
                hostDisplayName: settings.host_identity?.effectiveDisplayName, workspaceRoot: settings.effectiveWorkspaceRoot,
                modelNames: settings.model_profiles.filter(\.enabled).map(\.displayName), latencyMs: elapsedMs, isReachable: true, transport: transport)
            if let convID = container.chatManager.currentConversationId?.uuidString, !convID.isEmpty,
               let override = try? await WebAgentProvider.fetchConversationRuntimeSnapshotModelOverride(baseURL: connection.baseURL, token: connection.token, conversationId: convID, pinnedCertificateSHA256: model.tlsCertificateSHA256) {
                guard !Task.isCancelled else { return }
                activeHostModelOverride = override
            }
        } catch {
            guard !Task.isCancelled else { return }
            hostAgentSettings = nil; IOSModelsViewCache.hostAgentSettings = nil
            IOSPairedHostRoster.updateMetadata(hostID: connection.hostID, baseURLString: connection.baseURL.absoluteString, isReachable: false, transport: transport)
        }
    }

    private func modelListSection(title: String, items: [ModelInfo]) -> some View {
        Group {
            if !items.isEmpty {
                VStack(alignment: .leading, spacing: DesignTokens.spacing_sm) {
                    NolaSectionTitle(icon: "list.bullet.rectangle", title: title)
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

    private func modelRow(_ model: ModelInfo) -> some View {
        DisclosureGroup(isExpanded: Binding(get: { detailTarget?.id == model.id }, set: { detailTarget = $0 ? model : nil })) {
            modelDetailContent(model)
        } label: {
            let monogram = String(model.name.trimmingCharacters(in: .whitespacesAndNewlines).prefix(1)).uppercased()
            let badgeTint: Color = model.isWebBackend ? Color(red: 0.06, green: 0.58, blue: 0.53)
                : (model.isLocal ? Color(red: 0.42, green: 0.35, blue: 0.88) : Color(red: 0.25, green: 0.42, blue: 0.78))
            HStack(spacing: 12) {
                Text(verbatim: monogram.isEmpty ? "M" : monogram)
                    .font(.system(size: 14, weight: .bold, design: .rounded))
                    .foregroundStyle(isSelected(model) ? DesignTokens.onActionColor : badgeTint)
                    .frame(width: 34, height: 34)
                    .background(isSelected(model) ? DesignTokens.actionColor : badgeTint.opacity(colorScheme == .dark ? 0.18 : 0.11), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(isSelected(model) ? Color.clear : badgeTint.opacity(colorScheme == .dark ? 0.28 : 0.16), lineWidth: 0.75))
                VStack(alignment: .leading, spacing: 3) {
                    Text(model.name).font(.body.weight(isSelected(model) ? .semibold : .medium)).foregroundStyle(.primary).lineLimit(1)
                    Text(modelDetail(model)).font(.caption).foregroundStyle(.secondary).lineLimit(1)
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
                } else {
                    Button { select(model) } label: {
                        Text(mLoc("model.center.use", "Use")).font(.subheadline.weight(.semibold)).padding(.horizontal, 16).padding(.vertical, 8)
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill))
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
                    Button { sourceTab = 2 } label: {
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
                        if !model.isLocal {
                            Button { capabilityTarget = model } label: { Label(mLoc("model.center.execution_capabilities", "Capabilities"), systemImage: "checkmark.shield") }
                                .accessibilityIdentifier("model.capabilities.\(model.id)")
                            if [.chatCompletions, .responses, .anthropic, .gemini].contains(model.wireProtocol) {
                                Button { refreshCatalogOnOpen = true; protocolTarget = model } label: { Label(NSLocalizedString("model.chatgpt.refresh", comment: ""), systemImage: "arrow.clockwise") }
                                    .accessibilityIdentifier("model.refresh.\(model.id)")
                                Button { refreshCatalogOnOpen = false; protocolTarget = model } label: { Label(NSLocalizedString("model.connections.protocol", comment: "Protocol"), systemImage: "arrow.triangle.branch") }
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
            Button { statusMessage = nil; statusIsError = false } label: { Image(systemName: "xmark").frame(width: 44, height: 44) }
                .buttonStyle(.plain).foregroundStyle(.secondary).accessibilityLabel(mLoc("common.close", "Close"))
        }
        .padding(DesignTokens.spacing_md)
        .background(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).fill(tint.opacity(DesignTokens.overlaySoftOpacity)))
        .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(tint.opacity(0.22), lineWidth: 1))
    }

    private func applyDeletionFallback(for deleted: ModelInfo, from candidates: [ModelInfo]) {
        if let fallback = candidates.first(where: { !($0.id == deleted.id && $0.isLocal == deleted.isLocal) }) {
            ModelSelectionManager.saveSelectedModel(fallback); container.chatManager.selectModel(fallback); selectedModel = fallback
        } else {
            clearSelectedModelState(stopLocal: deleted.isLocal || container.useLocalModel)
        }
    }

    private func deleteConfiguredModel(_ model: ModelInfo) {
        let wasSelected = isSelected(model)
        ModelSelectionManager.removeModel(model)
        let remaining = models.filter { !($0.id == model.id && $0.isLocal == model.isLocal) }
        models = remaining
        if wasSelected { applyDeletionFallback(for: model, from: remaining) }
        Task {
            await reloadModelsAsync()
            if wasSelected, selectedModel == nil || (selectedModel?.id == model.id && selectedModel?.isLocal == model.isLocal) {
                applyDeletionFallback(for: model, from: models)
            }
        }
    }

    private func reloadModels() { Task { await reloadModelsAsync() } }

    @MainActor
    private func reloadModelsAsync() async {
        modelsReloadGeneration += 1
        let generation = modelsReloadGeneration
        let loaded = await Task.detached(priority: .userInitiated) { (ModelSelectionManager.getAvailableModels(), ModelSelectionManager.getLastSelectedModel()) }.value
        guard generation == modelsReloadGeneration else { return }
        models = loaded.0
        let resolvedSelected = container.chatManager.getCurrentModel() ?? loaded.1
        selectedModel = resolvedSelected
        IOSModelsViewCache.models = loaded.0; IOSModelsViewCache.selectedModel = resolvedSelected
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

    private func select(_ model: ModelInfo) {
        if model.isWebBackend, (model.baseURL?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != false || model.resolvedAPIKey?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != false) {
            sourceTab = 2; return
        }
        do { try ModelSelectionManager.commitSelectedModel(model, using: container.applicationRuntime) }
        catch {
            sourceTab = 0; runtimeErrorTitle = mLoc("model.center.selection_error.title", "Could not select model")
            runtimeError = error.localizedDescription; return
        }
        container.chatManager.selectModel(model, persistAsDefault: false)
        selectedModel = model; IOSModelsViewCache.selectedModel = model; onConfigured?(model); statusIsError = false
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
                    Toggle(mLoc("model.execution.reasoning", "Reasoning summaries"), isOn: $capabilities.reasoning)
                    Toggle(mLoc("model.execution.sampling", "Temperature and Top P"), isOn: $capabilities.samplingParameters)
                    Picker(mLoc("model.execution.output_field", "Chat output limit field"), selection: Binding(get: { capabilities.chatOutputTokenField ?? .auto }, set: { capabilities.chatOutputTokenField = $0 })) {
                        Text(mLoc("model.execution.output_auto", "Automatic")).tag(ChatOutputTokenField.auto)
                        Text(mLoc("model.execution.output_standard", "Standard limit")).tag(ChatOutputTokenField.maxTokens)
                        Text(mLoc("model.execution.output_completion", "Completion limit (newer models)")).tag(ChatOutputTokenField.maxCompletionTokens)
                    }
                }
                if let errorMessage { Text(errorMessage).foregroundStyle(.red) }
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
enum IOSHostConnectionDraftPolicy {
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

struct WebHostConfigurationView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme

    let existingModel: ModelInfo?
    let embedded: Bool
    let presentsPasteControl: Bool
    let activeHostSettings: WebAgentProvider.HostAgentSettings?
    let onDraftChanged: (Bool) -> Void
    let onVerificationChanged: (Task<Void, Never>?) -> Void
    let onPairingForgotten: (URL) -> Void
    let onSwitchHost: ((IOSPairedHostProfile) -> Void)?
    let onOpenHostSheet: ((IOSHostWorkspacePickerSheet.Tab) -> Void)?
    let onConnected: (ModelInfo, String) -> Void

    @StateObject private var lanBrowser = AppleLanHostBrowser()
    @State private var showLanDiscovery = false
    @State private var hostURL: String
    @State private var hasEditedHostURL = false
    @State private var accessToken: String
    @State private var verificationID: UUID?
    private var isConnecting: Bool { verificationID != nil }
    @State private var verifiedAddress: String?
    @State private var pairingToForget: URL?
    @State private var pasteboardReady = false
    @State private var pasteboardConnection: Task<Void, Never>?
    @State private var importedSetup: AppleHostConnectionSetup?
    @State private var rosterProfiles: [IOSPairedHostProfile] = IOSPairedHostRoster.loadProfiles()
    @State private var activeRosterHostID: String? = IOSPairedHostRoster.activeHostID()
    @State private var renameTarget: IOSPairedHostProfile?
    @State private var renameDraft: String = ""
    @State private var removeTarget: IOSPairedHostProfile?
    private enum ConnectionField: Hashable {
        case url
        case token
    }
    @FocusState private var connectionField: ConnectionField?
    private var hasDraft: Bool { hostURL != (existingModel?.baseURL ?? "") || !accessToken.isEmpty }
    @State private var confirmsDiscard = false
    @State private var connectionTask: Task<Void, Never>?
    @State private var errorMessage: String?

    init(
        existingModel: ModelInfo?, embedded: Bool = false, presentsPasteControl: Bool = true,
        activeHostSettings: WebAgentProvider.HostAgentSettings? = nil,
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
        self.onConnected = onConnected
        self.onPairingForgotten = onPairingForgotten
        self.onSwitchHost = onSwitchHost
        self.onOpenHostSheet = onOpenHostSheet
        self.onDraftChanged = onDraftChanged
        self.onVerificationChanged = onVerificationChanged
        _hostURL = State(initialValue: existingModel?.baseURL ?? "")
        _accessToken = State(initialValue: "")
    }

    @State private var pairedHost: URL? = nil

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
        hostURL = profile.baseURLString
        hasEditedHostURL = false
        accessToken = ""
        errorMessage = nil
        if let onSwitchHost {
            onSwitchHost(profile)
        } else {
            _ = IOSPairedHostRoster.setActiveHost(id: profile.id)
            let switched = ModelSelectionManager.webBackendModel(
                baseURL: profile.baseURLString,
                pinnedCertificateSHA256: profile.tlsCertificateSHA256
            )
            onConnected(switched, profile.hostID)
        }
        reloadRoster()
    }

    private func relativeTimeLabel(for date: Date) -> String {
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .short
        return formatter.localizedString(for: date, relativeTo: Date())
    }

    private func hostModelSummary(for profile: IOSPairedHostProfile) -> String {
        let formatSummary: (String, Int) -> String = { primary, count in
            count > 1 ? mFmt("model.host.card.models_count_format", "%@ + %lld more", primary, Int64(count)) : primary
        }
        if let settings = activeHostSettings {
            let enabled = settings.model_profiles.filter(\.enabled)
            guard !enabled.isEmpty else { return mLoc("model.host.models.empty", "No models configured on this Host yet.") }
            let primary = enabled.first(where: { settings.isDefaultModel($0) })?.displayName ?? enabled[0].displayName
            return formatSummary(primary, enabled.count)
        }
        return profile.lastModelNames.first.map { formatSummary($0, profile.lastModelNames.count) } ?? "—"
    }

    private func probeSavedHosts() async {
        let snapshot = IOSPairedHostRoster.loadProfiles()
        guard !snapshot.isEmpty else { return }
        await withTaskGroup(of: (String, Bool, Int?, String).self) { group in
            for profile in snapshot {
                guard let url = profile.baseURL, let token = IOSPairedHostRoster.token(for: profile), !token.isEmpty else { continue }
                group.addTask {
                    let result = await WebAgentProvider.probeHostLatency(baseURL: url, token: token, pinnedCertificateSHA256: profile.tlsCertificateSHA256, expectedHostID: profile.hostID)
                    return (profile.id, result.isReachable, result.latencyMs, result.transport)
                }
            }
            for await (id, reachable, latencyMs, transport) in group {
                guard !Task.isCancelled else { return }
                IOSPairedHostRoster.updateProbeResult(id: id, latencyMs: latencyMs, isReachable: reachable, transport: transport)
            }
        }
        if !Task.isCancelled { reloadRoster() }
    }

    @ViewBuilder
    private func activeHostCard(_ profile: IOSPairedHostProfile) -> some View {
        let isOnline = activeHostSettings != nil || profile.isReachable == true
        let isOffline = activeHostSettings == nil && profile.isReachable == false
        let transport = profile.lastTransport ?? profile.baseURL.map(IOSPairedHostRoster.transportLabel(for:)) ?? "Direct"
        let wsDisplay = (activeHostSettings?.effectiveWorkspaceRoot ?? profile.lastWorkspaceRoot).map(IOSPairedHostRoster.abbreviateWorkspacePath) ?? "—"
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(profile.displayName).font(.headline).foregroundStyle(.primary).lineLimit(1)
                    hostStatusRow(profile, isOnline: isOnline, isOffline: isOffline, transport: transport, dotSize: 7, includeRelativeWhenUnknown: false).font(.caption.weight(.medium))
                }
                Spacer(minLength: 4)
                Menu { hostManageMenuItems(for: profile) } label: {
                    Image(systemName: "ellipsis.circle").font(.body).foregroundStyle(.secondary).frame(width: 32, height: 32).contentShape(Rectangle())
                }.accessibilityIdentifier("model.host.roster.menu.\(profile.id)")
            }
            Divider()
            hostActiveActionRow(symbol: "folder", title: mLoc("model.host.workspace.title", "Workspace Directory"), subtitle: wsDisplay, truncationMode: .middle, actionLabel: mLoc("model.host.roster.switch", "Switch"), identifier: "model.host.active.switch_workspace", tab: .workspace)
            Divider()
            hostActiveActionRow(symbol: "sparkles", title: mLoc("chat.host_workspace.models_section", "Host Models"), subtitle: hostModelSummary(for: profile), truncationMode: .tail, actionLabel: mLoc("model.host.card.view_models", "View"), identifier: "model.host.active.view_models", tab: .models)
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).fill(DesignTokens.primaryColor.opacity(colorScheme == .dark ? 0.14 : 0.08)))
        .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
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
                Text("\(mLoc("model.host.status.offline", "Offline")) · \(relativeTimeLabel(for: profile.lastConnectedAt))").foregroundStyle(.secondary)
            } else {
                Text(includeRelativeWhenUnknown ? "\(transport) · \(relativeTimeLabel(for: profile.lastConnectedAt))" : transport).foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private func hostManageMenuItems(for profile: IOSPairedHostProfile) -> some View {
        Button { renameDraft = profile.displayName; renameTarget = profile } label: { Label(mLoc("model.host.roster.rename", "Rename"), systemImage: "pencil") }
        Button(role: .destructive) { removeTarget = profile } label: { Label(mLoc("model.host.roster.remove", "Remove"), systemImage: "trash") }
    }

    @ViewBuilder
    private func hostActiveActionRow(symbol: String, title: String, subtitle: String, truncationMode: Text.TruncationMode, actionLabel: String, identifier: String, tab: IOSHostWorkspacePickerSheet.Tab) -> some View {
        Button { onOpenHostSheet?(tab) } label: {
            HStack(alignment: .center, spacing: 10) {
                Image(systemName: symbol).font(.subheadline).foregroundStyle(.secondary).frame(width: 20)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.caption).foregroundStyle(.secondary)
                    Text(subtitle).font(.subheadline).foregroundStyle(.primary).lineLimit(1).truncationMode(truncationMode)
                }
                Spacer(minLength: 6)
                HStack(spacing: 2) { Text(actionLabel); Image(systemName: "chevron.right").font(.caption2.weight(.semibold)) }
                    .font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.primaryColor)
            }.contentShape(Rectangle())
        }.buttonStyle(.plain).disabled(onOpenHostSheet == nil).accessibilityIdentifier(identifier)
    }

    @ViewBuilder
    private func inactiveHostRow(_ profile: IOSPairedHostProfile) -> some View {
        let isOnline = profile.isReachable == true, isOffline = profile.isReachable == false
        let transport = profile.lastTransport ?? profile.baseURL.map(IOSPairedHostRoster.transportLabel(for:)) ?? "Direct"
        let actionTitle = isOffline ? mLoc("model.host.roster.reconnect", "Reconnect") : mLoc("model.host.roster.switch", "Switch")
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 10) {
                Image(systemName: profile.displayName.localizedCaseInsensitiveContains("macbook") ? "laptopcomputer" : "desktopcomputer").font(.title3).foregroundStyle(.secondary).frame(width: 26)
                VStack(alignment: .leading, spacing: 3) {
                    Text(profile.displayName).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                    hostStatusRow(profile, isOnline: isOnline, isOffline: isOffline, transport: transport, dotSize: 6, includeRelativeWhenUnknown: true).font(.caption)
                }
                Spacer(minLength: 4)
                Button(actionTitle) { switchToProfile(profile) }.buttonStyle(.bordered).controlSize(.small).disabled(isConnecting).accessibilityIdentifier("model.host.roster.switch.\(profile.id)")
                Menu {
                    Button { switchToProfile(profile) } label: { Label(actionTitle, systemImage: "arrow.left.arrow.right") }
                    hostManageMenuItems(for: profile)
                } label: { Image(systemName: "ellipsis.circle").font(.body).foregroundStyle(.secondary).frame(width: 28, height: 28).contentShape(Rectangle()) }
                .accessibilityIdentifier("model.host.roster.menu.\(profile.id)")
            }
            if let ws = profile.lastWorkspaceRoot, !ws.isEmpty {
                HStack(spacing: 6) {
                    Image(systemName: "folder").font(.caption).foregroundStyle(.secondary)
                    Text(IOSPairedHostRoster.abbreviateWorkspacePath(ws)).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }.padding(.leading, 36)
            }
        }.padding(.vertical, 4)
    }

    var body: some View {
        let pairedURL = pairedHost
        return Form {
            Group {
            Section {
                VStack(spacing: 12) {
                    HStack {
                        Text(mLoc("model.host.manager.title", "Hosts")).font(.title2.weight(.bold)).foregroundStyle(.primary)
                        Spacer()
                        Button { hostURL = ""; accessToken = ""; importedSetup = nil; hasEditedHostURL = true; errorMessage = nil; connectionField = .url } label: {
                            Image(systemName: "plus.circle").font(.title2).foregroundStyle(.primary)
                        }.buttonStyle(.plain).accessibilityLabel(mLoc("model.host.add_host", "Add Host")).accessibilityIdentifier("model.host.add_host")
                    }
                    Button {
                        if lanBrowser.isSearching { lanBrowser.stop(); showLanDiscovery = false }
                        else { showLanDiscovery = true; lanBrowser.start() }
                    } label: {
                        HStack(spacing: 8) {
                            if lanBrowser.isSearching { ProgressView().controlSize(.small) }
                            else { Image(systemName: "dot.radiowaves.left.and.right").font(.subheadline.weight(.semibold)) }
                            Text(lanBrowser.isSearching ? mLoc("model.host.lan.scanning", "Scanning LAN Hosts…") : mLoc("model.host.lan.discover", "Discover LAN Hosts")).font(.subheadline.weight(.semibold))
                        }
                        .foregroundStyle(DesignTokens.primaryColor).frame(maxWidth: .infinity).padding(.vertical, 10)
                        .background(Capsule().fill(DesignTokens.rowFillColor))
                        .overlay(Capsule().strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
                    }.buttonStyle(.plain).accessibilityIdentifier("model.host.lan.discover")
                }.listRowInsets(EdgeInsets(top: 6, leading: 0, bottom: 6, trailing: 0)).listRowBackground(Color.clear)
            }

            if showLanDiscovery || !lanBrowser.hosts.isEmpty {
                Section {
                    if let lanError = lanBrowser.lastError, !lanError.isEmpty {
                        Label(lanError, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red)
                    }
                    if lanBrowser.hosts.isEmpty {
                        HStack(spacing: 8) {
                            if lanBrowser.isSearching { ProgressView().controlSize(.small) }
                            Text(lanBrowser.isSearching ? mLoc("model.host.lan.searching_hint", "Looking for Nola Hosts on your local network…") : mLoc("model.host.lan.none_found", "No Nola Hosts found on this network.")).font(.caption).foregroundStyle(.secondary)
                        }
                    } else {
                        ForEach(lanBrowser.hosts) { discovered in
                            Button {
                                hostURL = discovered.origin.absoluteString; hasEditedHostURL = true; accessToken = ""; importedSetup = nil
                                errorMessage = nil; lanBrowser.stop(); showLanDiscovery = false; connectionField = .token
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
                } header: { Text(mLoc("model.host.lan.section_title", "Discovered on LAN")) }
            }

            if let activeProfile {
                Section {
                    activeHostCard(activeProfile).listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0)).listRowBackground(Color.clear)
                } header: { Text(mLoc("model.host.roster.current_section", "Current Connection")) }
            }

            if !inactiveProfiles.isEmpty {
                Section { ForEach(inactiveProfiles) { inactiveHostRow($0) } }
                header: { Text(mLoc("model.host.roster.previous_section", "Connected Hosts")) }
            }

            Section {
                LabeledContent {
                    if presentsPasteControl && pasteboardReady {
                        PasteButton(payloadType: String.self) { values in
                            guard !isConnecting else { return }
                            guard let text = values.first, let setup = AppleHostConnectionSetup.decode(text) else {
                                errorMessage = mLoc("model.web_host.invalid_setup", "Copy Connection Setup from Nola on the host, then paste it here."); return
                            }
                            connectionField = nil; importedSetup = setup; hasEditedHostURL = true
                            hostURL = setup.origin.absoluteString; accessToken = setup.accessToken; errorMessage = nil
                        }
                        .labelStyle(.titleAndIcon).controlSize(.large).tint(DesignTokens.infoColor).frame(minHeight: 44).disabled(isConnecting)
                        .accessibilityLabel(Text("model.web_host.paste_setup")).accessibilityIdentifier("model.web_host.paste_setup")
                    } else {
                        Image(systemName: "doc.on.clipboard").foregroundStyle(.secondary).frame(minHeight: 44).accessibilityHidden(true)
                    }
                } label: { Text("model.web_host.setup_payload") }

                if pairedURL == nil {
                    DisclosureGroup {
                        VStack(alignment: .leading, spacing: 8) { Text("model.web_host.setup.start"); Text("model.web_host.setup.copy") }
                            .font(.subheadline).foregroundStyle(.secondary).padding(.vertical, 4)
                    } label: { Label("model.web_host.setup", systemImage: "questionmark.circle") }
                    .accessibilityIdentifier("model.web_host.first_steps")
                }

                VStack(spacing: 0) {
                    if !isConnecting, let errorMessage, !errorMessage.isEmpty {
                        Label(errorMessage, systemImage: "exclamationmark.triangle.fill")
                            .font(.footnote).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 6)
                            .accessibilityElement(children: .combine).accessibilityIdentifier("model.web_host.validation_error")
                    }
                    TextField(mLoc("model.web_host.url", "Host URL"), text: Binding(get: { hostURL }, set: { value in
                        guard hostURL != value else { return }
                        hasEditedHostURL = true; accessToken = ""; importedSetup = nil; hostURL = value
                    }))
                    .textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                    .focused($connectionField, equals: .url).submitLabel(.next).onSubmit { connectionField = .token }
                    .accessibilityIdentifier("model.web_host.url_field").frame(minHeight: 44)
                    Divider()
                    SecureField(mLoc("model.web_host.token", "Access token"), text: $accessToken)
                        .textContentType(.oneTimeCode).focused($connectionField, equals: .token).submitLabel(.go).onSubmit { connect() }
                        .keyboardType(.asciiCapable).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .accessibilityIdentifier("model.web_host.token_field").frame(minHeight: 44)
                }.disabled(isConnecting)
                if pairedURL != nil { Text(mLoc("model.web_host.saved_token_hint", "Leave blank to use this host’s saved token.")).font(.footnote).foregroundStyle(.secondary) }
            } header: { Text(mLoc("model.web_host.connection", "Connection")) } footer: {
                if isConnecting { Text("model.web_host.checking.detail").accessibilityIdentifier("model.web_host.checking") }
                else if let errorMessage, !errorMessage.isEmpty { EmptyView() }
                else if verifiedAddress == hostURL && accessToken.isEmpty {
                    HStack(spacing: 8) {
                        Label("chat.host_pairing.verified", systemImage: "checkmark.circle").accessibilityIdentifier("model.web_host.verified")
                        if let url = IOSHostConnectionDraftPolicy.endpoint(hostURL) { iosTransportModeBadge(for: url) }
                    }
                } else if pairedURL != nil && accessToken.isEmpty {
                    HStack(spacing: 8) {
                        Label("chat.host_pairing.identity", systemImage: "checkmark.shield")
                        if let url = pairedURL { iosTransportModeBadge(for: url) }
                    }
                } else {
                    Text(mLoc("model.web_host.connection.footer", "Nola verifies the host before storing the token in this device's Keychain."))
                }
            }

            if embedded {
                Section { connectButton(paired: pairedURL != nil, prominent: true) }.listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
            }

            if let url = pairedURL {
                Section {
                    Button(role: .destructive) { pairingToForget = url } label: { Label(mLoc("model.web_host.forget_pairing", "Forget previous pairing"), systemImage: "trash") }
                        .disabled(isConnecting).accessibilityIdentifier("model.web_host.forget_pairing")
                } footer: { Text(mLoc("model.web_host.forget_pairing.footer", "Clears the remembered identity and saved token for this host address so you can pair again.")) }
            }

            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .disabled(isConnecting)
        .navigationTitle(embedded ? L10n.modelsTitle : NSLocalizedString("model.web_host.title", value: "Host connection", comment: "Web Host configuration title"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if !embedded {
                ToolbarItem(placement: .cancellationAction) {
                    Button(isConnecting ? NSLocalizedString("model.web_host.cancel_verification", comment: "") : L10n.cancel) {
                        if isConnecting { connectionTask?.cancel() }
                        else if hasDraft { connectionField = nil; confirmsDiscard = true }
                        else { dismiss() }
                    }
                    .accessibilityIdentifier(isConnecting ? "model.web_host.cancel_verification" : "model.web_host.close")
                }
                ToolbarItem(placement: .confirmationAction) { connectButton(paired: pairedURL != nil) }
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
        .alert(LocalizedStringKey("model.setup.discard_title"), isPresented: $confirmsDiscard) {
            Button("model.setup.discard", role: .destructive) { dismiss() }
            Button("model.setup.keep_editing", role: .cancel) {}
        }
        .task(id: "\(hostURL)|\(verifiedAddress ?? "")") {
            let draftURL = hostURL
            let resolved: URL? = await Task.detached(priority: .userInitiated) {
                guard let url = IOSHostConnectionDraftPolicy.endpoint(draftURL),
                      ModelSelectionManager.pairedWebHostIdentity(for: url) != nil else { return nil }
                return url
            }.value
            guard !Task.isCancelled else { return }
            pairedHost = resolved
        }
        .alert(Text("chat.host_pairing.forget.confirm.title"), isPresented: optionalPresented($pairingToForget), presenting: pairingToForget) { url in
            Button("chat.host_pairing.forget.confirm.action", role: .destructive) {
                guard ModelSelectionManager.forgetWebHostIdentity(for: url) else { errorMessage = String(localized: "model.web_host.error.forget"); return }
                NolaTailcatTransport.unregister(baseURL: url); NolaTailcatTransport.unregisterTransient(origin: url)
                IOSPairedHostRoster.removeHost(forBaseURL: url, forgetCredentials: false)
                onPairingForgotten(url); reloadRoster(); pairedHost = nil; verifiedAddress = nil; errorMessage = nil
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
                _ = IOSPairedHostRoster.removeHost(id: target.id, forgetCredentials: true); reloadRoster()
                if wasActive, let url = target.baseURL { onPairingForgotten(url); pairedHost = nil; verifiedAddress = nil }
                removeTarget = nil
            }
            Button(L10n.cancel, role: .cancel) { removeTarget = nil }
        } message: { Text($0.displayName) }
        .onAppear { reloadRoster() }
        .task(id: rosterProfiles.map(\.id).joined(separator: ",")) { await probeSavedHosts() }
        .onChange(of: activeHostSettings) { _, _ in reloadRoster() }
        .onChange(of: existingModel?.baseURL) { oldValue, newValue in
            guard !isConnecting else { return }
            if !hasEditedHostURL || hostURL == (oldValue ?? "") { hostURL = newValue ?? ""; hasEditedHostURL = false }
        }
        .onChange(of: hostURL) { _, _ in verifiedAddress = nil; errorMessage = nil }
        .onChange(of: accessToken) { _, value in if !value.isEmpty { verifiedAddress = nil; errorMessage = nil } }
        .onChange(of: hasDraft, initial: true) { _, value in onDraftChanged(value) }
        .onDisappear { connectionTask?.cancel(); lanBrowser.stop() }
    }

    @ViewBuilder
    private func connectButton(paired: Bool, prominent: Bool = false) -> some View {
        let button = Button {
            connect()
        } label: {
            Group {
                if isConnecting {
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
            .frame(maxWidth: prominent ? .infinity : nil, minHeight: prominent ? 48 : nil)
        }
        .disabled(isConnecting)
        .accessibilityIdentifier("model.web_host.connect")
        .accessibilityHint(paired ? Text("model.web_host.saved_token_hint") : Text("model.web_host.connect.accessibility_hint"))

        if prominent {
            button.buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_md))
        } else {
            button
        }
    }

    private func connect() {
        guard !isConnecting else { return }
        errorMessage = nil; verifiedAddress = nil
        let rawURL = hostURL.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = IOSHostConnectionDraftPolicy.endpoint(rawURL) else {
            connectionField = .url; errorMessage = mLoc("model.web_host.invalid_url", "Enter a valid HTTP or HTTPS Host URL."); return
        }
        guard MobileHostTransportPolicy.allows(url) else {
            connectionField = .url; errorMessage = mLoc("model.web_host.public_http_forbidden", "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."); return
        }
        let token = IOSHostConnectionDraftPolicy.token(entered: accessToken, for: url, original: pairedHost?.absoluteString, loadSaved: { ModelSelectionManager.webHostToken(for: rawURL) })
        guard !token.isEmpty else {
            connectionField = .token; errorMessage = mLoc("model.web_host.missing_token", "Enter the access token for this host."); return
        }
        let draftHostID: String? = (importedSetup.flatMap { AppleHostConnectionSetup.sameOrigin($0.origin, url) ? $0.hostID : nil }) ?? ModelSelectionManager.pairedWebHostIdentity(for: url)
        connectionField = nil
        let submittedAddress = hostURL, submittedToken = accessToken, attempt = UUID()
        verificationID = attempt
        connectionTask = Task { @MainActor in
            var committed = false
            defer {
                if !committed { NolaTailcatTransport.unregisterTransient(origin: url) }
                if verificationID == attempt { verificationID = nil; connectionTask = nil; onVerificationChanged(nil) }
            }
            do {
                if let draftHostID, !draftHostID.isEmpty { NolaTailcatTransport.registerTransient(origin: url, hostID: draftHostID, token: token, certificatePin: nil) }
                let probeStart = CFAbsoluteTimeGetCurrent()
                try await WebAgentProvider.validateToken(baseURL: url, token: token, pinnedCertificateSHA256: nil, expectedHostID: draftHostID)
                let probeMs = max(1, Int(((CFAbsoluteTimeGetCurrent() - probeStart) * 1000.0).rounded()))
                let settings = try await WebAgentProvider.fetchHostAgentSettings(baseURL: url, token: token, pinnedCertificateSHA256: nil, modelsOnly: true, expectedHostID: draftHostID)
                try Task.checkCancellation()
                guard settings.host_identity?.permission_protocol_version == WebAgentProvider.hostPermissionProtocolVersion,
                      let identity = settings.host_identity?.id.trimmingCharacters(in: .whitespacesAndNewlines), !identity.isEmpty else {
                    throw WebHostPairingFailure.unsupportedPermissionProtocol
                }
                if let setup = importedSetup, AppleHostConnectionSetup.sameOrigin(setup.origin, url), setup.hostID != identity { throw WebHostPairingFailure.identityChanged }
                guard verificationID == attempt, hostURL == submittedAddress, accessToken == submittedToken else { return }
                try ModelSelectionManager.saveVerifiedHostPairing(identity, token: token, for: url)
                NolaTailcatTransport.register(baseURL: url, token: token, hostID: identity, certificatePin: nil)
                NolaTailcatTransport.unregisterTransient(origin: url)
                let upserted = IOSPairedHostRoster.upsertHost(hostID: identity, displayName: settings.host_identity?.effectiveDisplayName, baseURLString: rawURL,
                    tlsCertificateSHA256: nil, lastWorkspaceRoot: settings.effectiveWorkspaceRoot, lastModelNames: settings.model_profiles.filter(\.enabled).map(\.displayName), makeActive: true)
                IOSPairedHostRoster.updateProbeResult(id: upserted.id, latencyMs: probeMs, isReachable: true, transport: IOSPairedHostRoster.transportLabel(for: url))
                reloadRoster(); committed = true
                let model = ModelSelectionManager.webBackendModel(baseURL: rawURL, pinnedCertificateSHA256: nil)
                accessToken = ""; connectionField = nil; hasEditedHostURL = false; verifiedAddress = submittedAddress
                onConnected(model, identity)
                if !embedded { dismiss() }
            } catch {
                guard !Task.isCancelled else { return }
                errorMessage = webHostPairingErrorMessage(error)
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
    @Environment(\.colorScheme) private var colorScheme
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
                    stream = OpenAIProvider(config: config).generateSummaryStream(input: try IOSModelInferenceTestRoute.cloudInput(configuration: config, parameters: parameters, message: text))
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
        var configuration = try IOSConversationRunConfiguration.directCloudProviderConfig(model: resolved.model,
            parameters: parameters, reasoningSelection: resolved.reasoningSelection, reasoningTier: resolved.reasoningTier)
        configuration.reasoningSummarySupported = resolved.reasoningSummarySupported
        return configuration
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


@ViewBuilder
private func iosTransportModeBadge(for url: URL) -> some View {
    let isTailcat: Bool = { if case .tailcat = NolaTailcatTransport.currentTransportMode(for: url) { return true }; return false }()
    Label(isTailcat ? mLoc("model.host.transport.tailcat", "Tailcat") : mLoc("model.host.transport.direct", "Direct"),
          systemImage: isTailcat ? "point.3.connected.trianglepath.dotted" : "network")
        .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
        .padding(.horizontal, 7).padding(.vertical, 2)
        .background(DesignTokens.surfaceColor, in: Capsule())
        .overlay(Capsule().strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
        .accessibilityIdentifier("model.host.transport_badge")
}

func webHostPairingErrorMessage(_ error: Error) -> String {
    if let tailcatMessage = NolaTailcatTransport.userFacingErrorMessage(for: error) { return tailcatMessage }
    if case let NolaError.llm(.network(underlying)) = error, (underlying as NSError).domain == "WebAgentProviderTailcat" { return underlying.localizedDescription }
    switch error {
    case WebHostPairingFailure.unsupportedPermissionProtocol: return mLoc("model.web_host.error.protocol", "This host uses an unsupported permission protocol. Update Nola on the host and try again.")
    case WebHostPairingFailure.identityChanged: return mLoc("model.web_host.error.identity_changed", "This address now identifies a different host. Forget the previous pairing before reconnecting.")
    case WebHostPairingFailure.secureStorageFailed: return mLoc("model.web_host.error.secure_storage", "The access token could not be stored securely on this device.")
    case WebHostPairingFailure.identityStorageFailed: return mLoc("model.web_host.error.pairing", "The verified host identity could not be saved. Try again.")
    case WebHostPairingFailure.rollbackFailed: return NSLocalizedString("model.web_host.error.rollback", comment: "Pairing rollback failed")
    default: break
    }
    if let urlError = error as? URLError {
        switch urlError.code {
        case .timedOut: return mLoc("model.web_host.error.timeout", "The host did not respond in time. Check that Nola Web Host is running and reachable.")
        case .cannotConnectToHost, .cannotFindHost, .dnsLookupFailed, .networkConnectionLost, .notConnectedToInternet:
            return mLoc("model.web_host.error.unreachable", "The host could not be reached. Check its address, network, and running status.")
        default: break
        }
    }
    let description = error.localizedDescription.lowercased()
    if description.contains("401") || description.contains("403") || description.contains("unauthorized") {
        return mLoc("model.web_host.error.unauthorized", "The access token was rejected. Copy the current token from the host and try again.")
    }
    return mLoc("model.web_host.error.generic", "The host could not be verified. Check the connection details and try again.")
}

nonisolated struct IOSChatGPTPlanModel: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let name: String
}

nonisolated struct IOSChatGPTPlanStatus: Decodable, Equatable, Sendable {
    let state: String
    let attemptId: String?
    let authorizationUrl: String?
    let account: String?
    let error: String?
    let models: [IOSChatGPTPlanModel]?
}

private struct IOSChatGPTAccountCard: View {
    @Environment(\.colorScheme) private var colorScheme
    let runtime: IOSApplicationRuntime
    let selectedModelID: String?
    let onSelectModel: (ModelInfo) -> Void

    @State private var status: IOSChatGPTPlanStatus?
    @State private var isBusy = false
    @State private var errorMessage: String?
    @State private var pollTask: Task<Void, Never>?

    init(runtime: IOSApplicationRuntime, selectedModelID: String?, onSelectModel: @escaping (ModelInfo) -> Void) {
        self.runtime = runtime; self.selectedModelID = selectedModelID; self.onSelectModel = onSelectModel
        _status = State(initialValue: IOSModelsViewCache.chatGPTStatus)
    }

    private var brandGreen: Color {
        colorScheme == .dark ? Color(red: 0.06, green: 0.64, blue: 0.50) : Color(red: 0.04, green: 0.46, blue: 0.35)
    }

    var body: some View {
        NolaCard {
            HStack(spacing: 12) {
                Image(systemName: "sparkles").font(.system(size: 16, weight: .semibold)).foregroundStyle(brandGreen)
                    .frame(width: 36, height: 36)
                    .background(brandGreen.opacity(colorScheme == .dark ? 0.20 : 0.12), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(brandGreen.opacity(0.28), lineWidth: 0.75))
                VStack(alignment: .leading, spacing: 2) {
                    Text(mLoc("model.chatgpt.title", "Sign in with ChatGPT")).font(.headline).foregroundStyle(DesignTokens.contentColor)
                    Text(subtitleText).font(.caption).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(2)
                }
                Spacer(minLength: 4)
                if status?.state == "connected" { Circle().fill(brandGreen).frame(width: 8, height: 8) }
            }
            if let errorMessage, !errorMessage.isEmpty { Text(errorMessage).font(.caption).foregroundStyle(DesignTokens.dangerColor) }
            switch status?.state {
            case "pending":
                HStack(spacing: 10) {
                    ProgressView().controlSize(.small)
                    Text(mLoc("model.chatgpt.pending", "Waiting for browser authorization…")).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor)
                    Spacer()
                    if let raw = status?.authorizationUrl, let url = URL(string: raw) {
                        Button(mLoc("model.chatgpt.reopen", "Open")) { UIApplication.shared.open(url) }.font(.caption.weight(.semibold))
                    }
                    Button(mLoc("common.cancel", "Cancel")) { cancelSignIn() }.font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.dangerColor)
                }
            case "connected":
                let planModels = status?.models ?? []
                if !planModels.isEmpty {
                    VStack(spacing: 6) {
                        ForEach(planModels) { item in
                            let isCurrent = selectedModelID == item.id
                            Button {
                                let sourcePrefix = item.id.split(separator: "/", maxSplits: 1).first.map(String.init) ?? item.id
                                onSelectModel(ModelInfo(id: item.id, name: item.name, source: "ChatGPT", isLocal: false, baseURL: sourcePrefix, upstreamModelId: item.id, wireProtocol: .responses))
                            } label: {
                                HStack(spacing: 10) {
                                    Text(verbatim: item.name).font(.subheadline.weight(isCurrent ? .semibold : .medium)).foregroundStyle(DesignTokens.contentColor).lineLimit(1)
                                    Spacer()
                                    if isCurrent { Image(systemName: "checkmark.circle.fill").foregroundStyle(brandGreen) }
                                    else { Text(mLoc("model.center.use", "Use")).font(.caption.weight(.semibold)).foregroundStyle(brandGreen) }
                                }
                                .padding(.horizontal, 12).padding(.vertical, 9)
                                .background(isCurrent ? brandGreen.opacity(0.12) : DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                HStack(spacing: 10) {
                    Button { runPlanAction("refresh-models") } label: { Text(mLoc("model.chatgpt.refresh", "Refresh models")).font(.subheadline.weight(.medium)).frame(maxWidth: .infinity) }
                        .buttonStyle(NolaSecondaryButtonStyle()).disabled(isBusy)
                    Button(role: .destructive) { runPlanAction("disconnect", cancelPoll: true) } label: { Text(mLoc("model.chatgpt.sign_out", "Sign Out")).font(.subheadline.weight(.medium)).frame(maxWidth: .infinity) }
                        .buttonStyle(NolaSecondaryButtonStyle()).disabled(isBusy)
                }
            default:
                Button { startSignIn() } label: {
                    HStack(spacing: 8) {
                        if isBusy { ProgressView().controlSize(.small).tint(DesignTokens.choiceSelectedForegroundColor) }
                        Text(mLoc("model.chatgpt.sign_in_button", "Sign in with ChatGPT")).font(.subheadline.weight(.semibold))
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(NolaPrimaryButtonStyle()).disabled(isBusy).accessibilityIdentifier("models.chatgpt.sign_in")
            }
        }
        .task { await loadStatus() }
        .onDisappear { pollTask?.cancel() }
    }

    private var subtitleText: String {
        if status?.state == "connected", let account = status?.account, !account.isEmpty { return account }
        return mLoc("model.chatgpt.subtitle", "Import your ChatGPT account to use GPT models directly without an API key.")
    }

    private func loadStatus() async {
        let rt = runtime
        if let fetched = await Task.detached(priority: .userInitiated, operation: { try? rt.chatgptPlanStatus() }).value {
            status = fetched; IOSModelsViewCache.chatGPTStatus = fetched
            if fetched.state == "pending" { beginPolling() }
        }
    }

    private func runPlanAction(_ action: String, cancelPoll: Bool = false, onSuccess: ((IOSChatGPTPlanStatus) async -> Void)? = nil) {
        isBusy = true; errorMessage = nil
        if cancelPoll { pollTask?.cancel() }
        let rt = runtime
        Task {
            do {
                let next = try await Task.detached(priority: .userInitiated) { try rt.chatgptPlanAction(action) }.value
                status = next; IOSModelsViewCache.chatGPTStatus = next; isBusy = false
                if let onSuccess { await onSuccess(next) }
            } catch { isBusy = false; errorMessage = error.localizedDescription }
        }
    }

    private func startSignIn() {
        runPlanAction("start") { next in
            if let raw = next.authorizationUrl, let url = URL(string: raw), url.scheme?.lowercased() == "https" { await UIApplication.shared.open(url) }
            beginPolling()
        }
    }

    private func beginPolling() {
        pollTask?.cancel()
        let rt = runtime
        pollTask = Task {
            for _ in 0..<180 {
                if Task.isCancelled { return }
                try? await Task.sleep(for: .seconds(1))
                if Task.isCancelled { return }
                guard let latest = await Task.detached(priority: .utility, operation: { try? rt.chatgptPlanStatus() }).value else { continue }
                status = latest; IOSModelsViewCache.chatGPTStatus = latest
                if latest.state != "pending" { if let err = latest.error, !err.isEmpty { errorMessage = err }; return }
            }
        }
    }

    private func cancelSignIn() {
        pollTask?.cancel()
        let attemptId = status?.attemptId, rt = runtime
        Task {
            if let next = await Task.detached(priority: .userInitiated, operation: { try? rt.chatgptPlanAction("cancel", attemptId: attemptId) }).value {
                status = next; IOSModelsViewCache.chatGPTStatus = next
            }
        }
    }
}

#Preview {
    ModelsView()
        .environmentObject(ServiceContainer())
}

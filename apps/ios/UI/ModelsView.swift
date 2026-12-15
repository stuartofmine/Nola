// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ModelsView logic in the iOS UI layer.
// - Interfaces:
//   - ModelsView
// - APIs:
//   - none
//
import SwiftUI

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
    @State private var models: [ModelInfo] = []
    @State private var selectedModel: ModelInfo? = nil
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

    private var localModels: [ModelInfo] {
        models.filter(\.isLocal).sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    private var cloudModels: [ModelInfo] {
        models.filter { !$0.isLocal && !$0.isWebBackend }
            .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    private var hostModels: [ModelInfo] {
        models.filter(\.isWebBackend)
            .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    private var runningLocalModel: LMModel? {
        MLXService.availableModels.first { localRuntime.isRunning($0) }
    }

    var body: some View {
        Group {
            if ownsNavigationStack {
                NavigationStack { content }
            } else {
                content
            }
        }
    }

    private var content: some View {
        VStack(spacing: 0) {
            HStack(spacing: 3) {
                sourceTabButton(0, title: NSLocalizedString("model.setup.service", value: "Service address", comment: "Service address tab"))
                sourceTabButton(1, title: NSLocalizedString("model.center.local_models", value: "Local models", comment: "Local models"))
                sourceTabButton(2, title: NSLocalizedString("model.center.host_models", value: "Host", comment: "Host"))
            }
            .padding(3)
            .background(
                Capsule()
                    .fill(DesignTokens.rowFillColor)
                    .overlay {
                        Capsule()
                            .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
                    }
            )
            .padding(.horizontal, 16)
            .padding(.top, 8)
            .padding(.bottom, 10)
            .overlay(alignment: .bottom) {
                Rectangle().fill(DesignTokens.hairlineBorderColor(for: colorScheme)).frame(height: 0.5)
            }
            Group {
                switch sourceTab {
                case 0:
                    apiContent
                case 1:
                    ModelDownloadView(embedded: true) { model in
                        select(model)
                        reloadModels()
                    }.environmentObject(container)
                default:
                    WebHostConfigurationView(
                        existingModel: hostModels.first, embedded: true, presentsPasteControl: sourceTab == 2,
                        activeHostSettings: hostAgentSettings,
                        onDraftChanged: { hostHasDraft = $0 },
                        onVerificationChanged: { hostVerificationTask = $0 },
                        onPairingForgotten: { forgottenURL in
                            IOSPairedHostRoster.removeHost(forBaseURL: forgottenURL, forgetCredentials: false)
                            hostAgentSettings = nil
                            hostPairingRevision += 1
                            NolaTailcatTransport.unregister(baseURL: forgottenURL)
                            NolaTailcatTransport.unregisterTransient(origin: forgottenURL)
                            let normalizedTarget = forgottenURL.absoluteString
                                .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
                                .lowercased()
                            let matchingModels = models.filter { model in
                                guard model.isWebBackend, let raw = model.baseURL else { return false }
                                return raw.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased() == normalizedTarget
                            }
                            for model in matchingModels {
                                ModelSelectionManager.removeModel(model)
                            }
                            if let current = container.chatManager.selectedModelInfo,
                               current.isWebBackend,
                               let raw = current.baseURL,
                               raw.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased() == normalizedTarget {
                                container.chatManager.selectedModelInfo = nil
                                container.configurationModel = nil
                                ModelSelectionManager.clearSelectedModel()
                                selectedModel = nil
                                container.reconfigureIfPossible(selectedModel: nil)
                            } else if !matchingModels.isEmpty {
                                container.reconfigureIfPossible(selectedModel: nil)
                            }
                            reloadModels()
                        },
                        onSwitchHost: { profile in
                            guard IOSPairedHostRoster.hasCredentials(for: profile) else {
                                statusIsError = true
                                statusMessage = NSLocalizedString(
                                    "model.host.roster.missing_credentials",
                                    value: "Saved credentials for this host were not found. Re-enter its access token to reconnect.",
                                    comment: "Missing host roster credentials"
                                )
                                return
                            }
                            _ = IOSPairedHostRoster.setActiveHost(id: profile.id)
                            let switchedModel = ModelSelectionManager.webBackendModel(
                                baseURL: profile.baseURLString,
                                pinnedCertificateSHA256: profile.tlsCertificateSHA256
                            )
                            hostAgentSettings = nil
                            hostPairingRevision += 1
                            select(switchedModel)
                            reloadModels()
                        },
                        onOpenHostSheet: { tab in
                            hostSheetInitialTab = tab
                        }
                    ) { configured, _ in
                        hostAgentSettings = nil
                        hostPairingRevision += 1
                        select(configured)
                        reloadModels()
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .navigationTitle(L10n.modelsTitle)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(DesignTokens.backgroundColor, for: .navigationBar)
        .toolbarBackground(.visible, for: .navigationBar)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button {
                    if let hostVerificationTask { hostVerificationTask.cancel() }
                    else if hasDraft { confirmsDiscard = true }
                    else { dismiss() }
                } label: {
                    if hostIsConnecting {
                        Text(NSLocalizedString("model.web_host.cancel_verification", comment: ""))
                    } else if ownsNavigationStack {
                        Text(L10n.close)
                    } else {
                        Image(systemName: "chevron.backward").accessibilityLabel(L10n.back)
                    }
                }
                .accessibilityIdentifier(hostIsConnecting ? "model.web_host.cancel_verification" : "model.setup.close")
            }
        }
        .navigationBarBackButtonHidden(!ownsNavigationStack)
        .background {
            if !ownsNavigationStack {
                ChatNavigationGestureBridge(isEnabled: !hasDraft && !hostIsConnecting)
                    .frame(width: 0, height: 0)
            }
        }
        .interactiveDismissDisabled(hasDraft || hostIsConnecting)
        .alert(
            NSLocalizedString("model.setup.discard_title", value: "Discard unsaved changes?", comment: "Discard model setup title"),
            isPresented: $confirmsDiscard
        ) {
            Button(NSLocalizedString("model.setup.discard", value: "Discard changes", comment: "Discard model setup"), role: .destructive) { dismiss() }
                .accessibilityIdentifier("model.setup.discard")
            Button(NSLocalizedString("model.setup.keep_editing", value: "Keep editing", comment: "Keep model setup draft"), role: .cancel) {}
                .accessibilityIdentifier("model.setup.keep_editing")
        }
        .task { await reloadModelsAsync() }
        .task(id: [hostModels.first?.baseURL ?? "", String(hostPairingRevision)]) {
            await refreshHostAgentSettings()
        }
        .sheet(item: $hostSheetInitialTab) { initialTab in
            if let model = hostModels.first,
               let connection = model.pairedHostConnection {
                let convID = (container.chatManager.currentConversationId ?? container.chatManager.ensureCurrentConversation())?.uuidString ?? ""
                let hostName = IOSPairedHostRoster.profile(forBaseURL: connection.baseURL.absoluteString)?.displayName
                    ?? hostAgentSettings?.host_identity?.effectiveDisplayName
                    ?? connection.baseURL.host
                    ?? connection.baseURL.absoluteString
                IOSHostWorkspacePickerSheet(
                    hostDisplayName: hostName,
                    isHostOnline: hostAgentSettings != nil,
                    baseURL: connection.baseURL,
                    token: connection.token,
                    pinnedCertificateSHA256: model.tlsCertificateSHA256,
                    conversationId: convID,
                    currentWorkspaceRoot: hostAgentSettings?.effectiveWorkspaceRoot
                        ?? IOSPairedHostRoster.profile(forBaseURL: connection.baseURL.absoluteString)?.lastWorkspaceRoot,
                    isScratchWorkspace: hostAgentSettings?.is_scratch_workspace ?? false,
                    hostModels: hostAgentSettings?.model_profiles.filter(\.enabled) ?? [],
                    defaultModelProfileID: hostAgentSettings?.defaultModelProfileID,
                    defaultModelID: hostAgentSettings?.defaultModelID,
                    currentModelOverride: activeHostModelOverride,
                    initialTab: initialTab,
                    onWorkspaceUpdated: { newPath, _ in
                        IOSPairedHostRoster.updateMetadata(
                            hostID: connection.hostID,
                            baseURLString: connection.baseURL.absoluteString,
                            workspaceRoot: newPath
                        )
                        hostPairingRevision += 1
                    },
                    onModelUpdated: { _, resolvedOverride in
                        activeHostModelOverride = resolvedOverride
                    }
                )
            }
        }
    }

    private func sourceTabButton(_ value: Int, title: String) -> some View {
        let isSelected = sourceTab == value
        return Button { withAnimation(.snappy(duration: 0.22)) { sourceTab = value } } label: {
            Text(title)
                .font(.system(size: 13.5, weight: isSelected ? .semibold : .medium))
                .foregroundStyle(isSelected ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
                .lineLimit(1)
                .minimumScaleFactor(0.85)
                .frame(maxWidth: .infinity, minHeight: 38)
                .background {
                    if isSelected {
                        Capsule()
                            .fill(colorScheme == .dark ? Color.white.opacity(0.11) : DesignTokens.surfaceColor)
                            .overlay {
                                Capsule()
                                    .strokeBorder(colorScheme == .dark ? Color.white.opacity(0.10) : DesignTokens.borderColor, lineWidth: 0.5)
                            }
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("model.setup.source.\(value)")
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private var apiContent: some View {
            NolaPage {
                IOSChatGPTAccountCard(
                    runtime: container.applicationRuntime,
                    selectedModelID: selectedModel?.id,
                    onSelectModel: { model in
                        select(model)
                    }
                )
                IOSModelSetupForm(service: IOSModelConnectionService(application: container.applicationRuntime), draft: $apiDraft) { model in
                    container.chatManager.selectModel(model, persistAsDefault: false)
                    reloadModels()
                    showsConfiguredModels = true
                    statusIsError = false
                    statusMessage = NSLocalizedString("model.setup.saved", value: "Saved and set as default · not tested", comment: "Configured model saved")
                    onConfigured?(model)
                }
                if let statusMessage, !statusMessage.isEmpty { statusBanner(statusMessage, isError: statusIsError) }
                if let messaging = hostAgentSettings?.messaging {
                    hostMessagingCard(messaging)
                }
                if !models.isEmpty {
                    DisclosureGroup(isExpanded: $showsConfiguredModels) {
                modelListSection(title: NSLocalizedString("model.center.local_models", value: "Local models", comment: "Local models section"), items: localModels)
                modelListSection(title: NSLocalizedString("model.center.cloud_models", value: "Cloud models", comment: "Cloud models section"), items: cloudModels)
                modelListSection(title: NSLocalizedString("model.center.host_models", value: "Host", comment: "Host models section"), items: hostModels)
                    } label: {
                        Text(NSLocalizedString("model.setup.configured", value: "Configured models", comment: "Configured models"))
                            .font(.headline).frame(minHeight: 44)
                    }
                    .disclosureGroupStyle(NolaRowDisclosureStyle())
                }

            }
            .navigationTitle(L10n.modelsTitle)
            .onReceive(container.chatManager.$selectedModelInfo) { info in
                selectedModel = info
            }
            .onReceive(container.modelDownloader.$downloadedModels) { _ in
                reloadModels()
            }
            .sheet(item: $parameterTarget) { model in
                NavigationStack {
                    ModelParametersView(modelID: model.id, displayName: model.name, isLocal: model.isLocal)
                }
            }
            .sheet(item: $protocolTarget) { model in
                NavigationStack {
                    IOSModelProtocolEditor(model: model, service: IOSModelConnectionService(application: container.applicationRuntime), refreshOnOpen: refreshCatalogOnOpen) { configured in
                        container.chatManager.selectModel(configured)
                        reloadModels()
                        onConfigured?(configured)
                    }
                }
            }
            .sheet(item: $capabilityTarget) { model in
                NavigationStack {
                    IOSModelExecutionCapabilitiesView(model: model) { capabilities in
                        let updated = try ModelSelectionManager.updateExecutionCapabilities(for: model, to: capabilities)
                        if isSelected(model) {
                            container.chatManager.selectModel(updated)
                            selectedModel = updated
                        }
                        reloadModels()
                    }
                }
            }
            .sheet(item: $modelTestTarget) { model in
                NavigationStack {
                    IOSModelInferenceTestView(model: model)
                        .environmentObject(container)
                }
            }
            .alert(
                runtimeErrorTitle ?? NSLocalizedString("model.center.runtime_error.title", value: "Local model could not start", comment: "Local model runtime error title"),
                isPresented: Binding(
                    get: { runtimeError != nil },
                    set: {
                        if !$0 {
                            runtimeError = nil
                            runtimeErrorTitle = nil
                        }
                    }
                )
            ) {
                Button(L10n.ok, role: .cancel) {
                    runtimeError = nil
                    runtimeErrorTitle = nil
                }
            } message: {
                Text(runtimeError ?? "")
            }
            .confirmationDialog(
                NSLocalizedString("model.delete.title", value: "Delete Model?", comment: "Delete configured model title"),
                isPresented: Binding(
                    get: { deleteTarget != nil },
                    set: { if !$0 { deleteTarget = nil } }
                ),
                titleVisibility: .visible
            ) {
                Button(L10n.modelDeleteConfirm, role: .destructive) {
                    if let target = deleteTarget {
                        deleteConfiguredModel(target)
                    }
                    deleteTarget = nil
                }
                Button(L10n.cancel, role: .cancel) { deleteTarget = nil }
            } message: {
                if let target = deleteTarget {
                    Text(target.name)
                }
            }
    }

    private func hostMessagingCard(_ messaging: WebAgentProvider.HostAgentSettings.Messaging) -> some View {
        let connected = messaging.channels.filter { $0.enabled && $0.state == "connected" }.count
        return NolaCard {
            HStack(alignment: .top, spacing: DesignTokens.spacing_sm) {
                NolaIconBadge(
                    icon: "message.badge.waveform",
                    tint: messaging.worker.enabled ? DesignTokens.successColor : .secondary,
                    size: DesignTokens.iconBadgeSizeSmall
                )
                .accessibilityIdentifier("model.host.messaging.card")
                VStack(alignment: .leading, spacing: 5) {
                    HStack(spacing: 6) {
                        Text(NSLocalizedString("model.host.messaging.title", value: "Messaging channels", comment: "Host messaging channels title"))
                            .font(.subheadline.weight(.semibold))
                        if let model = hostModels.first,
                           let connection = model.pairedHostConnection {
                            iosTransportModeBadge(for: connection.baseURL)
                        }
                    }
                    Text(String(format: NSLocalizedString(
                        "model.host.messaging.summary",
                        value: "%lld connected of %lld · background worker %@",
                        comment: "Host messaging channels summary"
                    ), Int64(connected), Int64(messaging.channels.count), messaging.worker.enabled
                        ? NSLocalizedString("model.host.messaging.running", value: "running", comment: "Messaging worker running")
                        : NSLocalizedString("model.host.messaging.stopped", value: "stopped", comment: "Messaging worker stopped")))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Text(NSLocalizedString(
                        "model.host.messaging.providers",
                        value: "Telegram · WhatsApp · WeChat Official Account · WeCom",
                        comment: "Supported Host messaging providers"
                    ))
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(DesignTokens.primaryColor)
                }
                Spacer(minLength: 0)
                if let model = hostModels.first,
                   model.pairedHostConnection != nil,
                   messaging.management_path != nil {
                    Button(NSLocalizedString("model.host.messaging.manage", value: "Manage on Host", comment: "Manage messaging channels on Host")) {
                        Task { await openHostMessagingManagement(messaging, model: model) }
                    }
                    .accessibilityIdentifier("model.host.messaging.manage")
                    .buttonStyle(NolaSecondaryButtonStyle())
                    .disabled(isOpeningHostManagement)
                    .overlay {
                        if isOpeningHostManagement { ProgressView().controlSize(.small) }
                    }
                }
            }
        }
    }

    @MainActor
    private func openHostMessagingManagement(
        _ messaging: WebAgentProvider.HostAgentSettings.Messaging,
        model: ModelInfo
    ) async {
        guard let connection = model.pairedHostConnection else { return }
        isOpeningHostManagement = true
        defer { isOpeningHostManagement = false }
        do {
            let url = try await WebAgentProvider.requestWebManagementURL(
                baseURL: connection.baseURL,
                token: connection.token,
                target: messaging.management_path ?? "/settings#channels",
                pinnedCertificateSHA256: model.tlsCertificateSHA256
            )
            openURL(url)
        } catch {
            statusIsError = true
            statusMessage = error.localizedDescription
        }
    }

    @MainActor
    private func refreshHostAgentSettings() async {
        hostAgentSettings = nil
        guard let model = hostModels.first,
              let connection = model.pairedHostConnection else { return }
        let start = CFAbsoluteTimeGetCurrent()
        do {
            let settings = try await WebAgentProvider.fetchHostAgentSettings(
                baseURL: connection.baseURL,
                token: connection.token,
                pinnedCertificateSHA256: model.tlsCertificateSHA256
            )
            let elapsedMs = max(1, Int(((CFAbsoluteTimeGetCurrent() - start) * 1000.0).rounded()))
            let transport = IOSPairedHostRoster.transportLabel(for: connection.baseURL)
            guard !Task.isCancelled else { return }
            guard settings.host_identity?.id == connection.hostID else {
                hostAgentSettings = nil
                statusIsError = true
                statusMessage = NSLocalizedString(
                    "model.host.identity_changed",
                    value: "The connected host identity changed. Forget the existing pairing before reconnecting.",
                    comment: "Host identity mismatch"
                )
                return
            }
            hostAgentSettings = settings
            IOSPairedHostRoster.updateMetadata(
                hostID: connection.hostID,
                baseURLString: connection.baseURL.absoluteString,
                hostDisplayName: settings.host_identity?.effectiveDisplayName,
                workspaceRoot: settings.effectiveWorkspaceRoot,
                modelNames: settings.model_profiles.filter(\.enabled).map(\.displayName),
                latencyMs: elapsedMs,
                isReachable: true,
                transport: transport
            )
            if let convID = container.chatManager.currentConversationId?.uuidString, !convID.isEmpty {
                if let override = try? await WebAgentProvider.fetchConversationRuntimeSnapshotModelOverride(
                    baseURL: connection.baseURL,
                    token: connection.token,
                    conversationId: convID,
                    pinnedCertificateSHA256: model.tlsCertificateSHA256
                ) {
                    guard !Task.isCancelled else { return }
                    activeHostModelOverride = override
                }
            }
        } catch {
            guard !Task.isCancelled else { return }
            hostAgentSettings = nil
            let transport = IOSPairedHostRoster.transportLabel(for: connection.baseURL)
            IOSPairedHostRoster.updateMetadata(
                hostID: connection.hostID,
                baseURLString: connection.baseURL.absoluteString,
                isReachable: false,
                transport: transport
            )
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
                            if model.id != items.last?.id || model.isLocal != items.last?.isLocal {
                                NolaDivider(leading: 24)
                            }
                        }
                    }
                }
            }
        }
    }

    private func modelRow(_ model: ModelInfo) -> some View {
        DisclosureGroup(isExpanded: Binding(
            get: { detailTarget?.id == model.id },
            set: { detailTarget = $0 ? model : nil }
        )) {
            modelDetailContent(model)
        } label: {
            let monogram = String(model.name.trimmingCharacters(in: .whitespacesAndNewlines).prefix(1)).uppercased()
            let badgeTint: Color = model.isWebBackend
                ? Color(red: 0.06, green: 0.58, blue: 0.53)
                : (model.isLocal ? Color(red: 0.42, green: 0.35, blue: 0.88) : Color(red: 0.25, green: 0.42, blue: 0.78))
            HStack(spacing: 12) {
                Text(verbatim: monogram.isEmpty ? "M" : monogram)
                    .font(.system(size: 14, weight: .bold, design: .rounded))
                    .foregroundStyle(isSelected(model) ? DesignTokens.onActionColor : badgeTint)
                    .frame(width: 34, height: 34)
                    .background(
                        isSelected(model)
                            ? DesignTokens.actionColor
                            : badgeTint.opacity(colorScheme == .dark ? 0.18 : 0.11),
                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(
                                isSelected(model) ? Color.clear : badgeTint.opacity(colorScheme == .dark ? 0.28 : 0.16),
                                lineWidth: 0.75
                            )
                    )
                VStack(alignment: .leading, spacing: 3) {
                    Text(model.name)
                        .font(.body.weight(isSelected(model) ? .semibold : .medium))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    Text(modelDetail(model))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                if isSelected(model) {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(DesignTokens.actionColor)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 54, alignment: .leading)
            .contentShape(Rectangle())
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
        .buttonStyle(.plain)
        .accessibilityIdentifier("model.row.\(model.id)")
    }

    private func modelDetailContent(_ model: ModelInfo) -> some View {
        VStack(alignment: .leading, spacing: DesignTokens.spacing_sm) {
            HStack(spacing: 6) {
                if model.isLocal {
                    Image(systemName: "arrow.down.circle.fill")
                    Text(NSLocalizedString("model.center.downloaded", value: "Downloaded", comment: "Downloaded local model badge"))
                }
                if model.isLocal,
                   let runtimeModel = resolveLocalModel(model) {
                    if localRuntime.isRunning(runtimeModel) {
                        Image(systemName: "bolt.fill").foregroundStyle(DesignTokens.successColor)
                        Text(NSLocalizedString("model.center.running", value: "Running", comment: "Running local model"))
                    } else if localRuntime.loadingModelName == runtimeModel.name {
                        ProgressView().controlSize(.small)
                        Text(NSLocalizedString("model.center.starting", value: "Starting", comment: "Starting local model"))
                    }
                }
            }
            .font(.caption2.weight(.medium))
            .foregroundStyle(.secondary)
            .padding(.leading, 28)

            HStack(spacing: 10) {
                if isSelected(model) {
                    Label(
                        NSLocalizedString("model.center.active", value: "Active", comment: "Active model badge"),
                        systemImage: "checkmark.circle.fill"
                    )
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.actionColor)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(DesignTokens.accentSubtleColor, in: Capsule())
                } else {
                    Button { select(model) } label: {
                        Text(NSLocalizedString("model.center.use", value: "Use", comment: "Use model button"))
                            .font(.subheadline.weight(.semibold))
                            .padding(.horizontal, 16)
                            .padding(.vertical, 8)
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill))
                }

                if model.isLocal,
                   let runtimeModel = resolveLocalModel(model) {
                    if localRuntime.isRunning(runtimeModel) {
                        Button { localRuntime.stop() } label: {
                            Label(NSLocalizedString("model.center.stop", value: "Stop", comment: "Stop local model"), systemImage: "stop.fill")
                                .font(.caption.weight(.semibold))
                                .padding(.horizontal, 12)
                                .frame(minHeight: 36)
                        }
                        .buttonStyle(NolaSecondaryButtonStyle())
                        .tint(.secondary)
                    } else if localRuntime.loadingModelName != runtimeModel.name && isSelected(model) {
                        Button { startLocalModel(runtimeModel) } label: {
                            Label(NSLocalizedString("model.center.start", value: "Start", comment: "Start local model"), systemImage: "play.fill")
                                .font(.caption.weight(.semibold))
                                .padding(.horizontal, 12)
                                .frame(minHeight: 36)
                        }
                        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill))
                        .disabled(runningLocalModel != nil)
                    }
                }

                if model.isWebBackend {
                    Button {
                        sourceTab = 2
                    } label: {
                        Label(
                            NSLocalizedString("model.center.configure_host", value: "Configure host", comment: "Configure host button"),
                            systemImage: "checkmark.shield"
                        )
                        .font(.caption.weight(.semibold))
                        .padding(.horizontal, 12)
                        .frame(minHeight: 36)
                    }
                    .buttonStyle(NolaSecondaryButtonStyle())
                    .accessibilityLabel(NSLocalizedString("model.center.configure_host", value: "Configure host", comment: "Configure host button"))
                }

                Spacer(minLength: 8)

                if !model.isWebBackend {
                    Menu {
                        Button {
                            modelTestTarget = model
                        } label: {
                            Label(
                                NSLocalizedString("model.test.title", value: "Test model", comment: "Test this configured model"),
                                systemImage: "gauge.with.dots.needle.67percent"
                            )
                        }
                        Button {
                            parameterTarget = model
                        } label: {
                            Label(
                                NSLocalizedString("model.center.parameters", value: "Parameters", comment: "Parameters button"),
                                systemImage: "slider.horizontal.3"
                            )
                        }
                        .accessibilityIdentifier("model.parameters.\(model.id)")

                        if !model.isLocal {
                            Button {
                                capabilityTarget = model
                            } label: {
                                Label(
                                    NSLocalizedString("model.center.execution_capabilities", value: "Capabilities", comment: "Cloud model execution capabilities"),
                                    systemImage: "checkmark.shield"
                                )
                            }
                            .accessibilityIdentifier("model.capabilities.\(model.id)")

                            if model.wireProtocol == .chatCompletions || model.wireProtocol == .responses || model.wireProtocol == .anthropic {
                                Button {
                                    refreshCatalogOnOpen = true
                                    protocolTarget = model
                                } label: {
                                    Label(NSLocalizedString("model.chatgpt.refresh", comment: ""), systemImage: "arrow.clockwise")
                                }
                                .accessibilityIdentifier("model.refresh.\(model.id)")
                                Button {
                                    refreshCatalogOnOpen = false
                                    protocolTarget = model
                                } label: {
                                    Label(NSLocalizedString("model.connections.protocol", comment: "Protocol"), systemImage: "arrow.triangle.branch")
                                }
                                .accessibilityIdentifier("model.protocol.\(model.id)")
                            }

                            Divider()

                            Button(role: .destructive) {
                                deleteTarget = model
                            } label: {
                                Label(L10n.commonDelete, systemImage: "trash")
                            }
                            .accessibilityIdentifier("model.delete.\(model.id)")
                        }
                    } label: {
                        Image(systemName: "ellipsis.circle")
                            .font(.title3)
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .frame(width: 44, height: 44)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(NSLocalizedString("model.center.more_actions", value: "Model actions", comment: "More actions menu for configured model"))
                    .accessibilityIdentifier("model.actions.\(model.id)")
                }
            }
            .padding(.leading, 28)

            if model.isLocal,
               let runtimeModel = resolveLocalModel(model),
               !localRuntime.isRunning(runtimeModel),
               localRuntime.loadingModelName != runtimeModel.name,
               isSelected(model),
               runningLocalModel != nil {
                Text(NSLocalizedString(
                    "model.center.start_blocked_hint",
                    value: "Stop the running local model before starting this one.",
                    comment: "Helper shown when Start is disabled because another local model is running"
                ))
                .font(.caption)
                .foregroundStyle(.secondary)
                .padding(.leading, 28)
            }
        }
        .padding(.vertical, DesignTokens.spacing_sm)
        .accessibilityElement(children: .contain)
    }

    private func statusBanner(_ message: String, isError: Bool = false) -> some View {
        let tint: Color = isError ? DesignTokens.dangerColor : DesignTokens.successColor
        return HStack(alignment: .top, spacing: DesignTokens.spacing_sm) {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(tint)
            Text(message)
                .font(.footnote)
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button {
                statusMessage = nil
                statusIsError = false
            } label: {
                Image(systemName: "xmark")
                    .frame(width: 44, height: 44)
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close action"))
        }
        .padding(DesignTokens.spacing_md)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .fill(tint.opacity(DesignTokens.overlaySoftOpacity))
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(tint.opacity(0.22), lineWidth: 1)
        )
    }

    private func deleteConfiguredModel(_ model: ModelInfo) {
        let wasSelected = isSelected(model)
        ModelSelectionManager.removeModel(model)
        let remaining = models.filter { !($0.id == model.id && $0.isLocal == model.isLocal) }
        models = remaining
        if wasSelected {
            if let fallback = remaining.first {
                ModelSelectionManager.saveSelectedModel(fallback)
                container.chatManager.selectModel(fallback)
                selectedModel = fallback
            } else {
                if model.isLocal || container.useLocalModel {
                    MLXService.shared.stop()
                }
                container.chatManager.selectedModelInfo = nil
                container.useLocalModel = false
                container.configurationModel = nil
                ModelSelectionManager.clearSelectedModel()
                container.reconfigureIfPossible(selectedModel: nil)
                selectedModel = nil
            }
        }
        Task {
            await reloadModelsAsync()
            if wasSelected,
               selectedModel == nil || (selectedModel?.id == model.id && selectedModel?.isLocal == model.isLocal) {
                let fallback = models.first { !($0.id == model.id && $0.isLocal == model.isLocal) }
                if let fallback {
                    ModelSelectionManager.saveSelectedModel(fallback)
                    container.chatManager.selectModel(fallback)
                    selectedModel = fallback
                } else {
                    if model.isLocal || container.useLocalModel {
                        MLXService.shared.stop()
                    }
                    container.chatManager.selectedModelInfo = nil
                    container.useLocalModel = false
                    container.configurationModel = nil
                    ModelSelectionManager.clearSelectedModel()
                    container.reconfigureIfPossible(selectedModel: nil)
                    selectedModel = nil
                }
            }
        }
    }

    private func reloadModels() {
        Task { await reloadModelsAsync() }
    }

    @MainActor
    private func reloadModelsAsync() async {
        modelsReloadGeneration += 1
        let generation = modelsReloadGeneration
        let loaded = await Task.detached(priority: .userInitiated) {
            (ModelSelectionManager.getAvailableModels(), ModelSelectionManager.getLastSelectedModel())
        }.value
        guard generation == modelsReloadGeneration else { return }
        models = loaded.0
        selectedModel = container.chatManager.getCurrentModel() ?? loaded.1
    }

    private func resolveLocalModel(_ model: ModelInfo) -> LMModel? {
        if let type = ModelDownloader.ModelType(rawValue: model.id),
           let mlxName = type.mlxModelName,
           let resolved = MLXService.availableModels.first(where: { $0.name == mlxName }) {
            return resolved
        }
        return MLXService.availableModels.first { $0.id == model.id || $0.name == model.id }
    }

    private func startLocalModel(_ model: LMModel) {
        Task {
            do {
                try await localRuntime.start(model: model)
            } catch {
                runtimeErrorTitle = NSLocalizedString("model.center.runtime_error.title", value: "Local model could not start", comment: "Local model runtime error title")
                runtimeError = error.localizedDescription
            }
        }
    }

    private func select(_ model: ModelInfo) {
        if model.isWebBackend,
           (model.baseURL?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != false
            || model.resolvedAPIKey?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != false) {
            sourceTab = 2
            return
        }
        do {
            try ModelSelectionManager.commitSelectedModel(model, using: container.applicationRuntime)
        } catch {
            sourceTab = 0
            runtimeErrorTitle = NSLocalizedString("model.center.selection_error.title", value: "Could not select model", comment: "Model selection error title")
            runtimeError = error.localizedDescription
            return
        }
        container.chatManager.selectModel(model, persistAsDefault: false)
        selectedModel = model
        onConfigured?(model)
        statusIsError = false
        statusMessage = model.isLocal
            ? String(
                format: NSLocalizedString(
                    "model.center.local_selected_format",
                    value: "%@ selected. Start it when you are ready to run locally.",
                    comment: "Local model selected without starting"
                ),
                model.name
            )
            : String(
                format: NSLocalizedString(
                    "model.center.remote_selected_format",
                    value: "%@ is now active.",
                    comment: "Remote model selected"
                ),
                model.name
            )
    }

    private func isSelected(_ model: ModelInfo) -> Bool {
        selectedModel?.id == model.id && selectedModel?.isLocal == model.isLocal
    }

    private func modelDetail(_ model: ModelInfo) -> String {
        if let baseURL = model.baseURL, let host = URL(string: baseURL)?.host, !host.isEmpty {
            return host
        }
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
        self.model = model
        self.onSave = onSave
        _capabilities = State(initialValue: model.executionCapabilities ?? .init(toolCalls: true))
    }

    var body: some View {
        Form {
            Group {
            Section {
                Text(NSLocalizedString("model.execution.hint", value: "Tool calls are enabled by default on import. Provider declarations and your explicit settings override this default.", comment: "Model execution capability guidance"))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                Toggle(NSLocalizedString("model.execution.tools", value: "Native tool calls", comment: "Tool-call capability"), isOn: $capabilities.toolCalls)
                Toggle(NSLocalizedString("model.execution.images", value: "Image input", comment: "Image-input capability"), isOn: $capabilities.imageInput)
                Toggle(NSLocalizedString("model.execution.reasoning", value: "Reasoning summaries", comment: "Public reasoning capability"), isOn: $capabilities.reasoning)
                Toggle(NSLocalizedString("model.execution.sampling", value: "Temperature and Top P", comment: "Sampling capability"), isOn: $capabilities.samplingParameters)
                Picker(NSLocalizedString("model.execution.output_field", value: "Chat output limit field", comment: "Chat Completions token-limit key"), selection: Binding(
                    get: { capabilities.chatOutputTokenField ?? .auto },
                    set: { capabilities.chatOutputTokenField = $0 }
                )) {
                    Text(NSLocalizedString("model.execution.output_auto", value: "Automatic", comment: "Provider default output field"))
                        .tag(ChatOutputTokenField.auto)
                    Text(NSLocalizedString("model.execution.output_standard", value: "Standard limit", comment: "Standard output token limit field"))
                        .tag(ChatOutputTokenField.maxTokens)
                    Text(NSLocalizedString("model.execution.output_completion", value: "Completion limit (newer models)", comment: "Completion output token limit field"))
                        .tag(ChatOutputTokenField.maxCompletionTokens)
                }
            }
            if let errorMessage {
                Text(errorMessage).foregroundStyle(.red)
            }
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .navigationTitle(model.name)
        .navigationBarTitleDisplayMode(.inline)
        .interactiveDismissDisabled(isDirty)
        .confirmationDialog(NSLocalizedString("common.discard_changes", value: "Discard Changes?", comment: "Discard changes confirmation"), isPresented: $showDiscardConfirmation) {
            Button(NSLocalizedString("common.discard", value: "Discard", comment: "Discard changes"), role: .destructive) { dismiss() }
            Button(L10n.cancel, role: .cancel) { }
        }
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button(L10n.cancel) {
                    if isDirty { showDiscardConfirmation = true } else { dismiss() }
                }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button(L10n.commonSave) {
                    do {
                        try onSave(capabilities)
                        dismiss()
                    } catch {
                        errorMessage = error.localizedDescription
                    }
                }
                .disabled(capabilities == (model.executionCapabilities ?? .init(toolCalls: true)))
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
        if let settings = activeHostSettings {
            let enabled = settings.model_profiles.filter(\.enabled)
            if enabled.isEmpty {
                return NSLocalizedString("model.host.models.empty", value: "No models configured on this Host yet.", comment: "No host models configured")
            }
            let primary = enabled.first(where: { settings.isDefaultModel($0) })?.displayName ?? enabled[0].displayName
            if enabled.count > 1 {
                return String(
                    format: NSLocalizedString("model.host.card.models_count_format", value: "%@ + %lld more", comment: "Active host model summary with count"),
                    primary,
                    Int64(enabled.count)
                )
            }
            return primary
        }
        if !profile.lastModelNames.isEmpty {
            let primary = profile.lastModelNames[0]
            if profile.lastModelNames.count > 1 {
                return String(
                    format: NSLocalizedString("model.host.card.models_count_format", value: "%@ + %lld more", comment: "Active host model summary with count"),
                    primary,
                    Int64(profile.lastModelNames.count)
                )
            }
            return primary
        }
        return "—"
    }

    private func probeSavedHosts() async {
        let snapshot = IOSPairedHostRoster.loadProfiles()
        guard !snapshot.isEmpty else { return }
        await withTaskGroup(of: (String, Bool, Int?, String).self) { group in
            for profile in snapshot {
                guard let url = profile.baseURL,
                      let token = IOSPairedHostRoster.token(for: profile),
                      !token.isEmpty else { continue }
                group.addTask {
                    let result = await WebAgentProvider.probeHostLatency(
                        baseURL: url,
                        token: token,
                        pinnedCertificateSHA256: profile.tlsCertificateSHA256,
                        expectedHostID: profile.hostID
                    )
                    return (profile.id, result.isReachable, result.latencyMs, result.transport)
                }
            }
            for await (id, reachable, latencyMs, transport) in group {
                guard !Task.isCancelled else { return }
                IOSPairedHostRoster.updateProbeResult(
                    id: id,
                    latencyMs: latencyMs,
                    isReachable: reachable,
                    transport: transport
                )
            }
        }
        if !Task.isCancelled {
            reloadRoster()
        }
    }

    @ViewBuilder
    private func activeHostCard(_ profile: IOSPairedHostProfile) -> some View {
        let isOnline = activeHostSettings != nil || profile.isReachable == true
        let isOffline = activeHostSettings == nil && profile.isReachable == false
        let transport = profile.lastTransport ?? profile.baseURL.map(IOSPairedHostRoster.transportLabel(for:)) ?? "Direct"
        let wsPath = activeHostSettings?.effectiveWorkspaceRoot ?? profile.lastWorkspaceRoot
        let wsDisplay = wsPath.map { IOSPairedHostRoster.abbreviateWorkspacePath($0) } ?? "—"

        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(profile.displayName)
                        .font(.headline)
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    HStack(spacing: 5) {
                        Circle()
                            .fill(isOnline ? DesignTokens.successColor : (isOffline ? Color.secondary : DesignTokens.warningColor))
                            .frame(width: 7, height: 7)
                        if isOnline {
                            let onlineText = NSLocalizedString("model.host.status.online", value: "Online", comment: "Host online status")
                            if let ms = profile.lastLatencyMs {
                                Text("\(onlineText) · \(transport) · \(ms)ms")
                                    .foregroundStyle(DesignTokens.successColor)
                            } else {
                                Text("\(onlineText) · \(transport)")
                                    .foregroundStyle(DesignTokens.successColor)
                            }
                        } else if isOffline {
                            let offlineText = NSLocalizedString("model.host.status.offline", value: "Offline", comment: "Host offline status")
                            Text("\(offlineText) · \(relativeTimeLabel(for: profile.lastConnectedAt))")
                                .foregroundStyle(.secondary)
                        } else {
                            Text(transport)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .font(.caption.weight(.medium))
                }
                Spacer(minLength: 4)
                Menu {
                    Button {
                        renameDraft = profile.displayName
                        renameTarget = profile
                    } label: {
                        Label(NSLocalizedString("model.host.roster.rename", value: "Rename", comment: "Rename host"), systemImage: "pencil")
                    }
                    Button(role: .destructive) {
                        removeTarget = profile
                    } label: {
                        Label(NSLocalizedString("model.host.roster.remove", value: "Remove", comment: "Remove host"), systemImage: "trash")
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                        .font(.body)
                        .foregroundStyle(.secondary)
                        .frame(width: 32, height: 32)
                        .contentShape(Rectangle())
                }
                .accessibilityIdentifier("model.host.roster.menu.\(profile.id)")
            }

            Divider()

            Button {
                onOpenHostSheet?(.workspace)
            } label: {
                HStack(alignment: .center, spacing: 10) {
                    Image(systemName: "folder")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .frame(width: 20)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(NSLocalizedString("model.host.workspace.title", value: "Workspace Directory", comment: "Host workspace directory label"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Text(wsDisplay)
                            .font(.subheadline)
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                    Spacer(minLength: 6)
                    HStack(spacing: 2) {
                        Text(NSLocalizedString("model.host.roster.switch", value: "Switch", comment: "Switch active host"))
                        Image(systemName: "chevron.right")
                            .font(.caption2.weight(.semibold))
                    }
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(DesignTokens.primaryColor)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(onOpenHostSheet == nil)
            .accessibilityIdentifier("model.host.active.switch_workspace")

            Divider()

            Button {
                onOpenHostSheet?(.models)
            } label: {
                HStack(alignment: .center, spacing: 10) {
                    Image(systemName: "sparkles")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .frame(width: 20)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(NSLocalizedString("chat.host_workspace.models_section", value: "Host Models", comment: "Host models section in workspace picker"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Text(hostModelSummary(for: profile))
                            .font(.subheadline)
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                    Spacer(minLength: 6)
                    HStack(spacing: 2) {
                        Text(NSLocalizedString("model.host.card.view_models", value: "View", comment: "View host models action"))
                        Image(systemName: "chevron.right")
                            .font(.caption2.weight(.semibold))
                    }
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(DesignTokens.primaryColor)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(onOpenHostSheet == nil)
            .accessibilityIdentifier("model.host.active.view_models")
        }
        .padding(14)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .fill(DesignTokens.primaryColor.opacity(colorScheme == .dark ? 0.14 : 0.08))
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
        )
        .accessibilityIdentifier("model.host.active_card")
    }

    @ViewBuilder
    private func inactiveHostRow(_ profile: IOSPairedHostProfile) -> some View {
        let isOnline = profile.isReachable == true
        let isOffline = profile.isReachable == false
        let transport = profile.lastTransport ?? profile.baseURL.map(IOSPairedHostRoster.transportLabel(for:)) ?? "Direct"
        let actionTitle = isOffline
            ? NSLocalizedString("model.host.roster.reconnect", value: "Reconnect", comment: "Reconnect offline host")
            : NSLocalizedString("model.host.roster.switch", value: "Switch", comment: "Switch active host")

        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 10) {
                Image(systemName: profile.displayName.localizedCaseInsensitiveContains("macbook") ? "laptopcomputer" : "desktopcomputer")
                    .font(.title3)
                    .foregroundStyle(.secondary)
                    .frame(width: 26)
                VStack(alignment: .leading, spacing: 3) {
                    Text(profile.displayName)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    HStack(spacing: 5) {
                        Circle()
                            .fill(isOnline ? DesignTokens.successColor : Color.secondary.opacity(0.6))
                            .frame(width: 6, height: 6)
                        if isOnline {
                            let onlineText = NSLocalizedString("model.host.status.online", value: "Online", comment: "Host online status")
                            if let ms = profile.lastLatencyMs {
                                Text("\(onlineText) · \(transport) · \(ms)ms")
                                    .foregroundStyle(DesignTokens.successColor)
                            } else {
                                Text("\(onlineText) · \(transport)")
                                    .foregroundStyle(DesignTokens.successColor)
                            }
                        } else if isOffline {
                            let offlineText = NSLocalizedString("model.host.status.offline", value: "Offline", comment: "Host offline status")
                            Text("\(offlineText) · \(relativeTimeLabel(for: profile.lastConnectedAt))")
                                .foregroundStyle(.secondary)
                        } else {
                            Text("\(transport) · \(relativeTimeLabel(for: profile.lastConnectedAt))")
                                .foregroundStyle(.secondary)
                        }
                    }
                    .font(.caption)
                }
                Spacer(minLength: 4)
                Button(actionTitle) {
                    switchToProfile(profile)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(isConnecting)
                .accessibilityIdentifier("model.host.roster.switch.\(profile.id)")

                Menu {
                    Button {
                        switchToProfile(profile)
                    } label: {
                        Label(actionTitle, systemImage: "arrow.left.arrow.right")
                    }
                    Button {
                        renameDraft = profile.displayName
                        renameTarget = profile
                    } label: {
                        Label(NSLocalizedString("model.host.roster.rename", value: "Rename", comment: "Rename host"), systemImage: "pencil")
                    }
                    Button(role: .destructive) {
                        removeTarget = profile
                    } label: {
                        Label(NSLocalizedString("model.host.roster.remove", value: "Remove", comment: "Remove host"), systemImage: "trash")
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                        .font(.body)
                        .foregroundStyle(.secondary)
                        .frame(width: 28, height: 28)
                        .contentShape(Rectangle())
                }
                .accessibilityIdentifier("model.host.roster.menu.\(profile.id)")
            }

            if let ws = profile.lastWorkspaceRoot, !ws.isEmpty {
                HStack(spacing: 6) {
                    Image(systemName: "folder")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Text(IOSPairedHostRoster.abbreviateWorkspacePath(ws))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                .padding(.leading, 36)
            }
        }
        .padding(.vertical, 4)
    }

    var body: some View {
        let pairedURL = pairedHost
        return Form {
            Group {
            Section {
                VStack(spacing: 12) {
                    HStack {
                        Text(NSLocalizedString("model.host.manager.title", value: "Hosts", comment: "Multi-Host Manager header title"))
                            .font(.title2.weight(.bold))
                            .foregroundStyle(.primary)
                        Spacer()
                        Button {
                            hostURL = ""
                            accessToken = ""
                            importedSetup = nil
                            hasEditedHostURL = true
                            errorMessage = nil
                            connectionField = .url
                        } label: {
                            Image(systemName: "plus.circle")
                                .font(.title2)
                                .foregroundStyle(.primary)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(NSLocalizedString("model.host.add_host", value: "Add Host", comment: "Add new host button"))
                        .accessibilityIdentifier("model.host.add_host")
                    }

                    Button {
                        if lanBrowser.isSearching {
                            lanBrowser.stop()
                            showLanDiscovery = false
                        } else {
                            showLanDiscovery = true
                            lanBrowser.start()
                        }
                    } label: {
                        HStack(spacing: 8) {
                            if lanBrowser.isSearching {
                                ProgressView()
                                    .controlSize(.small)
                            } else {
                                Image(systemName: "dot.radiowaves.left.and.right")
                                    .font(.subheadline.weight(.semibold))
                            }
                            Text(lanBrowser.isSearching
                                ? NSLocalizedString("model.host.lan.scanning", value: "Scanning LAN Hosts…", comment: "Scanning LAN hosts button label")
                                : NSLocalizedString("model.host.lan.discover", value: "Discover LAN Hosts", comment: "Discover LAN hosts button label"))
                                .font(.subheadline.weight(.semibold))
                        }
                        .foregroundStyle(DesignTokens.primaryColor)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 10)
                        .background(
                            Capsule()
                                .fill(DesignTokens.rowFillColor)
                        )
                        .overlay(
                            Capsule()
                                .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
                        )
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("model.host.lan.discover")
                }
                .listRowInsets(EdgeInsets(top: 6, leading: 0, bottom: 6, trailing: 0))
                .listRowBackground(Color.clear)
            }

            if showLanDiscovery || !lanBrowser.hosts.isEmpty {
                Section {
                    if let lanError = lanBrowser.lastError, !lanError.isEmpty {
                        Label(lanError, systemImage: "exclamationmark.triangle.fill")
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                    if lanBrowser.hosts.isEmpty {
                        HStack(spacing: 8) {
                            if lanBrowser.isSearching {
                                ProgressView().controlSize(.small)
                            }
                            Text(lanBrowser.isSearching
                                ? NSLocalizedString("model.host.lan.searching_hint", value: "Looking for Nola Hosts on your local network…", comment: "LAN discovery searching hint")
                                : NSLocalizedString("model.host.lan.none_found", value: "No Nola Hosts found on this network.", comment: "No LAN hosts found"))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } else {
                        ForEach(lanBrowser.hosts) { discovered in
                            Button {
                                hostURL = discovered.origin.absoluteString
                                hasEditedHostURL = true
                                accessToken = ""
                                importedSetup = nil
                                errorMessage = nil
                                lanBrowser.stop()
                                showLanDiscovery = false
                                connectionField = .token
                            } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: "desktopcomputer")
                                        .foregroundStyle(DesignTokens.primaryColor)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(discovered.displayName)
                                            .font(.subheadline.weight(.semibold))
                                            .foregroundStyle(.primary)
                                            .lineLimit(1)
                                        Text(discovered.origin.absoluteString)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                    }
                                    Spacer(minLength: 4)
                                    if discovered.tailcatAvailable {
                                        Text(NSLocalizedString("model.host.transport.tailcat", value: "Tailcat", comment: "Tailcat transport badge"))
                                            .font(.caption2.weight(.medium))
                                            .foregroundStyle(.secondary)
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 2)
                                            .background(DesignTokens.rowFillColor, in: Capsule())
                                    }
                                    Text(NSLocalizedString("model.host.lan.select", value: "Use", comment: "Select discovered LAN host"))
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(DesignTokens.primaryColor)
                                }
                            }
                            .accessibilityIdentifier("model.host.lan.item.\(discovered.id)")
                        }
                    }
                } header: {
                    Text(NSLocalizedString("model.host.lan.section_title", value: "Discovered on LAN", comment: "Discovered LAN hosts section"))
                }
            }

            if let activeProfile {
                Section {
                    activeHostCard(activeProfile)
                        .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
                        .listRowBackground(Color.clear)
                } header: {
                    Text(NSLocalizedString("model.host.roster.current_section", value: "Current Connection", comment: "Current active host connection section"))
                }
            }

            if !inactiveProfiles.isEmpty {
                Section {
                    ForEach(inactiveProfiles) { profile in
                        inactiveHostRow(profile)
                    }
                } header: {
                    Text(NSLocalizedString("model.host.roster.previous_section", value: "Connected Hosts", comment: "Previously connected hosts section"))
                }
            }

            Section {
                // Page-style tabs may build offscreen siblings during presentation.
                // Constructing a system paste control contacts the pasteboard service.
                LabeledContent {
                    if presentsPasteControl && pasteboardReady {
                        PasteButton(payloadType: String.self) { values in
                            guard !isConnecting else { return }
                            guard let text = values.first, let setup = AppleHostConnectionSetup.decode(text) else {
                                errorMessage = NSLocalizedString("model.web_host.invalid_setup", value: "Copy Connection Setup from Nola on the host, then paste it here.", comment: "Invalid host setup")
                                return
                            }
                            connectionField = nil
                            importedSetup = setup
                            hasEditedHostURL = true
                            hostURL = setup.origin.absoluteString
                            accessToken = setup.accessToken
                            errorMessage = nil
                        }
                        .labelStyle(.titleAndIcon)
                        .controlSize(.large)
                        .frame(minHeight: 44)
                        .disabled(isConnecting)
                        .accessibilityLabel(Text("model.web_host.paste_setup"))
                        .accessibilityIdentifier("model.web_host.paste_setup")
                    } else {
                        Image(systemName: "doc.on.clipboard")
                            .foregroundStyle(.secondary)
                            .frame(minHeight: 44)
                            .accessibilityHidden(true)
                    }
                } label: {
                    Text("model.web_host.setup_payload")
                }

                if pairedURL == nil {
                    DisclosureGroup {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("model.web_host.setup.start")
                            Text("model.web_host.setup.copy")
                        }
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .padding(.vertical, 4)
                    } label: {
                        Label("model.web_host.setup", systemImage: "questionmark.circle")
                    }
                    .accessibilityIdentifier("model.web_host.first_steps")
                }

                // Both responders must exist when Next is pressed, even when
                // the keyboard covers the bottom of this Form.
                VStack(spacing: 0) {
                    // A section footer can disappear below the keyboard when
                    // validation moves focus back to the address field.
                    if !isConnecting, let errorMessage, !errorMessage.isEmpty {
                        Label(errorMessage, systemImage: "exclamationmark.triangle.fill")
                            .font(.footnote)
                            .foregroundStyle(.red)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.vertical, 6)
                            .accessibilityElement(children: .combine)
                            .accessibilityIdentifier("model.web_host.validation_error")
                    }
                    TextField(
                        NSLocalizedString("model.web_host.url", value: "Host URL", comment: "Web Host URL field"),
                        text: Binding(get: { hostURL }, set: { value in
                            guard hostURL != value else { return }
                            hasEditedHostURL = true
                            accessToken = ""
                            importedSetup = nil
                            hostURL = value
                        })
                    )
                    .textContentType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType(.URL)
                    .focused($connectionField, equals: .url)
                    .submitLabel(.next)
                    .onSubmit { connectionField = .token }
                    .accessibilityIdentifier("model.web_host.url_field")
                    .frame(minHeight: 44)

                    Divider()

                    SecureField(
                        NSLocalizedString("model.web_host.token", value: "Access token", comment: "Web Host access token field"),
                        text: $accessToken
                    )
                    // A Host access token is not a website password. Nola owns its
                    // verified Keychain persistence. A nil content type still lets
                    // UIKit infer a login form and present Save Password after
                    // pairing; mark the pairing code explicitly instead.
                    .textContentType(.oneTimeCode)
                    .focused($connectionField, equals: .token)
                    .submitLabel(.go)
                    .onSubmit { connect() }
                    .keyboardType(.asciiCapable)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .accessibilityIdentifier("model.web_host.token_field")
                    .frame(minHeight: 44)
                }
                .disabled(isConnecting)
                if pairedURL != nil {
                    Text(NSLocalizedString("model.web_host.saved_token_hint", value: "Leave blank to use this host’s saved token.", comment: "Saved host token hint"))
                        .font(.footnote).foregroundStyle(.secondary)
                }

            } header: {
                Text(NSLocalizedString("model.web_host.connection", value: "Connection", comment: "Web Host connection section"))
            } footer: {
                if isConnecting {
                    Text("model.web_host.checking.detail")
                        .accessibilityIdentifier("model.web_host.checking")
                } else if let errorMessage, !errorMessage.isEmpty {
                    EmptyView()
                } else if verifiedAddress == hostURL && accessToken.isEmpty {
                    HStack(spacing: 8) {
                        Label("chat.host_pairing.verified", systemImage: "checkmark.circle")
                            .accessibilityIdentifier("model.web_host.verified")
                        if let url = IOSHostConnectionDraftPolicy.endpoint(hostURL) {
                            iosTransportModeBadge(for: url)
                        }
                    }
                } else if pairedURL != nil && accessToken.isEmpty {
                    HStack(spacing: 8) {
                        Label("chat.host_pairing.identity", systemImage: "checkmark.shield")
                        if let url = pairedURL {
                            iosTransportModeBadge(for: url)
                        }
                    }
                } else {
                    Text(NSLocalizedString(
                        "model.web_host.connection.footer",
                        value: "Nola verifies the host before storing the token in this device's Keychain.",
                        comment: "Web Host connection footer"
                    ))
                }
            }

            if embedded {
                Section {
                    connectButton(paired: pairedURL != nil, prominent: true)
                }
                .listRowInsets(EdgeInsets())
                .listRowBackground(Color.clear)
            }

            if let url = pairedURL {
                Section {
                    Button(role: .destructive) {
                        pairingToForget = url
                    } label: {
                        Label(
                            NSLocalizedString(
                                "model.web_host.forget_pairing",
                                value: "Forget previous pairing",
                                comment: "Forget paired Web Host identity"
                            ),
                            systemImage: "trash"
                        )
                    }
                    .disabled(isConnecting)
                    .accessibilityIdentifier("model.web_host.forget_pairing")
                } footer: {
                    Text(NSLocalizedString(
                        "model.web_host.forget_pairing.footer",
                        value: "Clears the remembered identity and saved token for this host address so you can pair again.",
                        comment: "Forget paired Web Host identity footer"
                    ))
                }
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
        .alert(Text("chat.host_pairing.forget.confirm.title"), isPresented: Binding(
            get: { pairingToForget != nil }, set: { if !$0 { pairingToForget = nil } }
        ), presenting: pairingToForget) { url in
            Button("chat.host_pairing.forget.confirm.action", role: .destructive) {
                guard ModelSelectionManager.forgetWebHostIdentity(for: url) else {
                    errorMessage = String(localized: "model.web_host.error.forget")
                    return
                }
                NolaTailcatTransport.unregister(baseURL: url)
                NolaTailcatTransport.unregisterTransient(origin: url)
                IOSPairedHostRoster.removeHost(forBaseURL: url, forgetCredentials: false)
                onPairingForgotten(url)
                reloadRoster()
                pairedHost = nil
                verifiedAddress = nil
                errorMessage = nil
            }
            .accessibilityIdentifier("chat.host_pairing.forget.confirm.action")
            Button("common.cancel", role: .cancel) {}
        } message: { _ in
            Text("model.web_host.forget_pairing.footer")
        }
        .alert(
            NSLocalizedString("model.host.roster.rename_title", value: "Rename Host", comment: "Rename host alert title"),
            isPresented: Binding(
                get: { renameTarget != nil },
                set: { if !$0 { renameTarget = nil } }
            ),
            presenting: renameTarget
        ) { target in
            TextField(
                NSLocalizedString("model.host.roster.name_placeholder", value: "Host name", comment: "Host name placeholder"),
                text: $renameDraft
            )
            Button(L10n.cancel, role: .cancel) { renameTarget = nil }
            Button(L10n.done) {
                IOSPairedHostRoster.renameHost(id: target.id, displayName: renameDraft)
                reloadRoster()
                renameTarget = nil
            }
        }
        .alert(
            NSLocalizedString("model.host.roster.remove_title", value: "Remove Host?", comment: "Remove host alert title"),
            isPresented: Binding(
                get: { removeTarget != nil },
                set: { if !$0 { removeTarget = nil } }
            ),
            presenting: removeTarget
        ) { target in
            Button(NSLocalizedString("model.host.roster.remove", value: "Remove", comment: "Remove host"), role: .destructive) {
                let wasActive = target.id == activeRosterHostID
                _ = IOSPairedHostRoster.removeHost(id: target.id, forgetCredentials: true)
                reloadRoster()
                if wasActive, let url = target.baseURL {
                    onPairingForgotten(url)
                    pairedHost = nil
                    verifiedAddress = nil
                }
                removeTarget = nil
            }
            Button(L10n.cancel, role: .cancel) { removeTarget = nil }
        } message: { target in
            Text(target.displayName)
        }
        .onAppear { reloadRoster() }
        .task(id: rosterProfiles.map(\.id).joined(separator: ",")) {
            await probeSavedHosts()
        }
        .onChange(of: activeHostSettings) { _, _ in
            reloadRoster()
        }
        .onChange(of: existingModel?.baseURL) { oldValue, newValue in
            guard !isConnecting else { return }
            let previousBaseline = oldValue ?? ""
            if !hasEditedHostURL || hostURL == previousBaseline {
                hostURL = newValue ?? ""
                hasEditedHostURL = false
            }
        }
        .onChange(of: hostURL) { _, _ in
            verifiedAddress = nil
            errorMessage = nil
        }
        .onChange(of: accessToken) { _, value in
            if !value.isEmpty {
                verifiedAddress = nil
                errorMessage = nil
            }
        }
        .onChange(of: hasDraft, initial: true) { _, value in
            onDraftChanged(value)
        }
        .onDisappear {
            connectionTask?.cancel()
            lanBrowser.stop()
        }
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
        errorMessage = nil
        verifiedAddress = nil
        let rawURL = hostURL.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = IOSHostConnectionDraftPolicy.endpoint(rawURL) else {
            connectionField = .url
            errorMessage = NSLocalizedString("model.web_host.invalid_url", value: "Enter a valid HTTP or HTTPS Host URL.", comment: "Invalid Web Host URL error")
            return
        }
        guard MobileHostTransportPolicy.allows(url) else {
            connectionField = .url
            errorMessage = NSLocalizedString("model.web_host.public_http_forbidden", value: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network.", comment: "Public HTTP Web Host error")
            return
        }
        let token = IOSHostConnectionDraftPolicy.token(
            entered: accessToken, for: url, original: pairedHost?.absoluteString,
            loadSaved: { ModelSelectionManager.webHostToken(for: rawURL) }
        )
        guard !token.isEmpty else {
            connectionField = .token
            errorMessage = NSLocalizedString("model.web_host.missing_token", value: "Enter the access token for this host.", comment: "Missing Web Host token error")
            return
        }
        let draftHostID: String? = {
            if let setup = importedSetup, AppleHostConnectionSetup.sameOrigin(setup.origin, url) {
                return setup.hostID
            }
            return ModelSelectionManager.pairedWebHostIdentity(for: url)
        }()
        connectionField = nil
        let submittedAddress = hostURL
        let submittedToken = accessToken
        let attempt = UUID()
        verificationID = attempt
        connectionTask = Task { @MainActor in
            var committed = false
            defer {
                if !committed {
                    NolaTailcatTransport.unregisterTransient(origin: url)
                }
                if verificationID == attempt {
                    verificationID = nil
                    connectionTask = nil
                    onVerificationChanged(nil)
                }
            }
            do {
                if let draftHostID, !draftHostID.isEmpty {
                    NolaTailcatTransport.registerTransient(
                        origin: url,
                        hostID: draftHostID,
                        token: token,
                        certificatePin: nil
                    )
                }
                let probeStart = CFAbsoluteTimeGetCurrent()
                try await WebAgentProvider.validateToken(
                    baseURL: url,
                    token: token,
                    pinnedCertificateSHA256: nil,
                    expectedHostID: draftHostID
                )
                let probeMs = max(1, Int(((CFAbsoluteTimeGetCurrent() - probeStart) * 1000.0).rounded()))
                let settings = try await WebAgentProvider.fetchHostAgentSettings(
                    baseURL: url,
                    token: token,
                    pinnedCertificateSHA256: nil,
                    modelsOnly: true,
                    expectedHostID: draftHostID
                )
                try Task.checkCancellation()
                guard settings.host_identity?.permission_protocol_version == WebAgentProvider.hostPermissionProtocolVersion,
                      let identity = settings.host_identity?.id.trimmingCharacters(in: .whitespacesAndNewlines),
                      !identity.isEmpty else {
                    throw WebHostPairingFailure.unsupportedPermissionProtocol
                }
                if let setup = importedSetup, AppleHostConnectionSetup.sameOrigin(setup.origin, url), setup.hostID != identity {
                    throw WebHostPairingFailure.identityChanged
                }
                guard verificationID == attempt, hostURL == submittedAddress, accessToken == submittedToken else { return }
                try ModelSelectionManager.saveVerifiedHostPairing(identity, token: token, for: url)
                NolaTailcatTransport.register(baseURL: url, token: token, hostID: identity, certificatePin: nil)
                NolaTailcatTransport.unregisterTransient(origin: url)
                let transport = IOSPairedHostRoster.transportLabel(for: url)
                let upserted = IOSPairedHostRoster.upsertHost(
                    hostID: identity,
                    displayName: settings.host_identity?.effectiveDisplayName,
                    baseURLString: rawURL,
                    tlsCertificateSHA256: nil,
                    lastWorkspaceRoot: settings.effectiveWorkspaceRoot,
                    lastModelNames: settings.model_profiles.filter(\.enabled).map(\.displayName),
                    makeActive: true
                )
                IOSPairedHostRoster.updateProbeResult(
                    id: upserted.id,
                    latencyMs: probeMs,
                    isReachable: true,
                    transport: transport
                )
                reloadRoster()
                committed = true
                let model = ModelSelectionManager.webBackendModel(
                    baseURL: rawURL,
                    pinnedCertificateSHA256: nil
                )
                // The verified token is now owned by Keychain. Remove the
                // transient field value before the form disappears so UIKit
                // does not offer to save this pairing secret as a login.
                accessToken = ""
                connectionField = nil
                hasEditedHostURL = false
                verifiedAddress = submittedAddress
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
    @State private var prompt = NSLocalizedString("model.test.default_prompt", value: "Explain what Nola can do in three concise bullet points.", comment: "Default model test prompt")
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
            NolaPageHeader(
                icon: "gauge.with.dots.needle.67percent",
                title: NSLocalizedString("model.test.title", value: "Test model", comment: "Model inference test title"),
                subtitle: model.name
            )
            NolaCard {
                NolaSectionTitle(icon: "bubble.left", title: NSLocalizedString("model.test.prompt", value: "Test prompt", comment: "Model test prompt"))
                TextEditor(text: $prompt)
                    .frame(minHeight: 140)
                    .padding(DesignTokens.spacing_sm)
                    .scrollContentBackground(.hidden)
                    .background(DesignTokens.secondaryBackgroundColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                    }
                    .accessibilityIdentifier("model.test.prompt")
                HStack {
                    Button(NSLocalizedString("model.center.parameters", value: "Parameters", comment: "Model parameters")) {
                        showParameters = true
                    }
                    .buttonStyle(NolaSecondaryButtonStyle())
                    Spacer()
                    Button {
                        isRunning ? stop() : run()
                    } label: {
                        Text(isRunning
                            ? NSLocalizedString("model.test.stop", value: "Stop", comment: "Stop model test")
                            : NSLocalizedString("model.test.run", value: "Run", comment: "Run model test"))
                            .font(.subheadline.weight(.semibold))
                            .padding(.horizontal, DesignTokens.spacing_lg)
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_md))
                    .disabled(!isRunning && prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            NolaCard {
                NolaSectionTitle(icon: "stopwatch", title: NSLocalizedString("model.test.metrics", value: "Metrics", comment: "Model test metrics"))
                metric(NSLocalizedString("model.test.first_token", value: "First token", comment: "First token latency"), firstTokenLatency)
                metric(NSLocalizedString("model.test.total_time", value: "Total time", comment: "Model test duration"), totalDuration)
                HStack {
                    Text(NSLocalizedString("model.test.characters", value: "Characters", comment: "Generated character count"))
                    Spacer()
                    Text(output.count.formatted()).monospacedDigit()
                }
            }
            NolaCard {
                HStack {
                    NolaSectionTitle(icon: "text.bubble", title: NSLocalizedString("model.test.output", value: "Output", comment: "Model test output"))
                    Spacer()
                    if isRunning { ProgressView().controlSize(.small) }
                }
                if let errorMessage {
                    Text(errorMessage).foregroundStyle(DesignTokens.dangerColor).textSelection(.enabled)
                }
                if output.isEmpty {
                    Text(NSLocalizedString("model.test.empty", value: "Run a model test to inspect its response here.", comment: "Empty model test output"))
                        .foregroundStyle(.secondary)
                } else {
                    ChatSmoothStreamingMarkdownView(content: output, isStreaming: isRunning)
                        .textSelection(.enabled)
                }
            }
        }
        .navigationTitle(model.name)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button(NSLocalizedString("model.test.close", value: "Close", comment: "Close model test")) { dismiss() }
            }
        }
        .navigationDestination(isPresented: $showParameters) {
            ModelParametersView(modelID: model.id, displayName: model.name, isLocal: model.isLocal)
        }
        .onDisappear { stop() }
    }

    private func metric(_ label: String, _ value: TimeInterval?) -> some View {
        HStack {
            Text(label)
            Spacer()
            Text(value.map { String(format: "%.2f s", $0) } ?? "—").monospacedDigit()
        }
    }

    private func run() {
        let text = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        stop()
        runGeneration += 1
        let generation = runGeneration
        output = ""
        errorMessage = nil
        firstTokenLatency = nil
        totalDuration = nil
        let start = Date()
        startedAt = start
        isRunning = true
        runTask = Task { @MainActor in
            do {
                let parameters = ModelParametersStore.shared.loadParameters(for: model.id, isLocal: model.isLocal)
                let stream: AsyncThrowingStream<String, Error>
                if model.isLocal {
                    let downloaded = ModelDownloader.ModelType(rawValue: model.id)
                        .map { container.modelDownloader.isModelDownloaded($0) } ?? false
                    guard let local = IOSModelInferenceTestRoute.localRuntimeModel(model, downloaded: downloaded) else {
                        throw NolaError.llm(.notConfigured)
                    }
                    try await MLXService.shared.start(model: local)
                    try Task.checkCancellation()
                    stream = try await MLXService.shared.generate(
                        prompt: text, systemPrompt: parameters.customSystemPrompt.isEmpty ? nil : parameters.customSystemPrompt,
                        model: local, temperature: Float(parameters.temperature), maxTokens: parameters.maxOutputTokens,
                        topP: Float(parameters.topP), topK: parameters.topK, enableThinking: parameters.showThinking,
                        repetitionPenalty: Float(LocalSamplingSettings(parameters: parameters).repetitionPenalty), maxContextTokens: parameters.maxContextLength,
                        seed: parameters.seed
                    )
                } else {
                    let configuration = try IOSModelInferenceTestRoute.cloudConfiguration(model, parameters: parameters,
                        using: container.applicationRuntime)
                    let input = try IOSModelInferenceTestRoute.cloudInput(configuration: configuration,
                        parameters: parameters, message: text)
                    stream = OpenAIProvider(config: configuration).generateSummaryStream(input: input)
                }
                for try await chunk in stream {
                    try Task.checkCancellation()
                    guard generation == runGeneration else { return }
                    if !chunk.isEmpty && firstTokenLatency == nil {
                        firstTokenLatency = Date().timeIntervalSince(start)
                    }
                    output += chunk
                }
            } catch is CancellationError {
                // Stop is an explicit user action, not a failed inference.
            } catch {
                if generation == runGeneration { errorMessage = error.localizedDescription }
            }
            guard generation == runGeneration else { return }
            totalDuration = Date().timeIntervalSince(start)
            isRunning = false
            runTask = nil
        }
    }

    private func stop() {
        runGeneration += 1
        runTask?.cancel()
        runTask = nil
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
    let mode = NolaTailcatTransport.currentTransportMode(for: url)
    let isTailcat: Bool = {
        if case .tailcat = mode { return true }
        return false
    }()
    let label = isTailcat
        ? NSLocalizedString("model.host.transport.tailcat", value: "Tailcat", comment: "Tailcat transport badge")
        : NSLocalizedString("model.host.transport.direct", value: "Direct", comment: "Direct transport badge")
    let symbol = isTailcat ? "point.3.connected.trianglepath.dotted" : "network"
    Label(label, systemImage: symbol)
        .font(.caption2.weight(.medium))
        .foregroundStyle(.secondary)
        .padding(.horizontal, 7)
        .padding(.vertical, 2)
        .background(DesignTokens.surfaceColor, in: Capsule())
        .overlay(Capsule().strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
        .accessibilityIdentifier("model.host.transport_badge")
}

func webHostPairingErrorMessage(_ error: Error) -> String {
    if let tailcatMessage = NolaTailcatTransport.userFacingErrorMessage(for: error) {
        return tailcatMessage
    }
    if case let NolaError.llm(.network(underlying)) = error,
       (underlying as NSError).domain == "WebAgentProviderTailcat" {
        return underlying.localizedDescription
    }
    switch error {
    case WebHostPairingFailure.unsupportedPermissionProtocol:
        return NSLocalizedString("model.web_host.error.protocol", value: "This host uses an unsupported permission protocol. Update Nola on the host and try again.", comment: "Unsupported Web Host protocol")
    case WebHostPairingFailure.identityChanged:
        return NSLocalizedString("model.web_host.error.identity_changed", value: "This address now identifies a different host. Forget the previous pairing before reconnecting.", comment: "Changed Web Host identity")
    case WebHostPairingFailure.secureStorageFailed:
        return NSLocalizedString("model.web_host.error.secure_storage", value: "The access token could not be stored securely on this device.", comment: "Web Host secure storage failure")
    case WebHostPairingFailure.identityStorageFailed:
        return NSLocalizedString("model.web_host.error.pairing", value: "The verified host identity could not be saved. Try again.", comment: "Web Host pairing storage failure")
    case WebHostPairingFailure.rollbackFailed:
        return NSLocalizedString("model.web_host.error.rollback", comment: "Pairing rollback failed")
    default:
        break
    }

    if let urlError = error as? URLError {
        switch urlError.code {
        case .timedOut:
            return NSLocalizedString("model.web_host.error.timeout", value: "The host did not respond in time. Check that Nola Web Host is running and reachable.", comment: "Web Host timeout")
        case .cannotConnectToHost, .cannotFindHost, .dnsLookupFailed, .networkConnectionLost, .notConnectedToInternet:
            return NSLocalizedString("model.web_host.error.unreachable", value: "The host could not be reached. Check its address, network, and running status.", comment: "Web Host unreachable")
        default:
            break
        }
    }

    let description = error.localizedDescription.lowercased()
    if description.contains("401") || description.contains("403") || description.contains("unauthorized") {
        return NSLocalizedString("model.web_host.error.unauthorized", value: "The access token was rejected. Copy the current token from the host and try again.", comment: "Web Host unauthorized")
    }
    return NSLocalizedString("model.web_host.error.generic", value: "The host could not be verified. Check the connection details and try again.", comment: "Generic Web Host connection failure")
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

    private let brandGreen = Color(red: 0.06, green: 0.64, blue: 0.50)

    var body: some View {
        NolaCard {
            HStack(spacing: 12) {
                Image(systemName: "sparkles")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(brandGreen)
                    .frame(width: 36, height: 36)
                    .background(brandGreen.opacity(colorScheme == .dark ? 0.20 : 0.12), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(brandGreen.opacity(0.28), lineWidth: 0.75)
                    )
                VStack(alignment: .leading, spacing: 2) {
                    Text(NSLocalizedString("model.chatgpt.title", value: "Sign in with ChatGPT", comment: "ChatGPT account sign in title"))
                        .font(.headline)
                        .foregroundStyle(DesignTokens.contentColor)
                    Text(subtitleText)
                        .font(.caption)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .lineLimit(2)
                }
                Spacer(minLength: 4)
                if status?.state == "connected" {
                    Circle()
                        .fill(brandGreen)
                        .frame(width: 8, height: 8)
                }
            }

            if let errorMessage, !errorMessage.isEmpty {
                Text(errorMessage)
                    .font(.caption)
                    .foregroundStyle(DesignTokens.dangerColor)
            }

            switch status?.state {
            case "pending":
                HStack(spacing: 10) {
                    ProgressView().controlSize(.small)
                    Text(NSLocalizedString("model.chatgpt.pending", value: "Waiting for browser authorization…", comment: "ChatGPT OAuth pending"))
                        .font(.footnote)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                    Spacer()
                    if let raw = status?.authorizationUrl, let url = URL(string: raw) {
                        Button(NSLocalizedString("model.chatgpt.reopen", value: "Open", comment: "Reopen browser")) {
                            UIApplication.shared.open(url)
                        }
                        .font(.caption.weight(.semibold))
                    }
                    Button(NSLocalizedString("common.cancel", value: "Cancel", comment: "Cancel")) {
                        cancelSignIn()
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(DesignTokens.dangerColor)
                }

            case "connected":
                let planModels = status?.models ?? []
                if !planModels.isEmpty {
                    VStack(spacing: 6) {
                        ForEach(planModels) { item in
                            let isCurrent = selectedModelID == item.id
                            Button {
                                let sourcePrefix = item.id.split(separator: "/", maxSplits: 1).first.map(String.init) ?? item.id
                                let info = ModelInfo(
                                    id: item.id,
                                    name: item.name,
                                    source: "ChatGPT",
                                    isLocal: false,
                                    baseURL: sourcePrefix,
                                    upstreamModelId: item.id,
                                    wireProtocol: .responses
                                )
                                onSelectModel(info)
                            } label: {
                                HStack(spacing: 10) {
                                    Text(verbatim: item.name)
                                        .font(.subheadline.weight(isCurrent ? .semibold : .medium))
                                        .foregroundStyle(DesignTokens.contentColor)
                                        .lineLimit(1)
                                    Spacer()
                                    if isCurrent {
                                        Image(systemName: "checkmark.circle.fill")
                                            .foregroundStyle(brandGreen)
                                    } else {
                                        Text(NSLocalizedString("model.center.use", value: "Use", comment: "Use model button"))
                                            .font(.caption.weight(.semibold))
                                            .foregroundStyle(brandGreen)
                                    }
                                }
                                .padding(.horizontal, 12)
                                .padding(.vertical, 9)
                                .background(
                                    (isCurrent ? brandGreen.opacity(0.12) : DesignTokens.rowFillColor),
                                    in: RoundedRectangle(cornerRadius: 11, style: .continuous)
                                )
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                HStack(spacing: 10) {
                    Button {
                        refreshModels()
                    } label: {
                        Text(NSLocalizedString("model.chatgpt.refresh", value: "Refresh models", comment: "Refresh ChatGPT models"))
                            .font(.subheadline.weight(.medium))
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(NolaSecondaryButtonStyle())
                    .disabled(isBusy)

                    Button(role: .destructive) {
                        signOut()
                    } label: {
                        Text(NSLocalizedString("model.chatgpt.sign_out", value: "Sign Out", comment: "Sign out ChatGPT account"))
                            .font(.subheadline.weight(.medium))
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(NolaSecondaryButtonStyle())
                    .disabled(isBusy)
                }

            default:
                Button {
                    startSignIn()
                } label: {
                    HStack(spacing: 8) {
                        if isBusy { ProgressView().controlSize(.small).tint(DesignTokens.choiceSelectedForegroundColor) }
                        Text(NSLocalizedString("model.chatgpt.sign_in_button", value: "Sign in with ChatGPT", comment: "Start ChatGPT sign in"))
                            .font(.subheadline.weight(.semibold))
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(NolaPrimaryButtonStyle())
                .disabled(isBusy)
                .accessibilityIdentifier("models.chatgpt.sign_in")
            }
        }
        .task { await loadStatus() }
        .onDisappear { pollTask?.cancel() }
    }

    private var subtitleText: String {
        if status?.state == "connected", let account = status?.account, !account.isEmpty {
            return account
        }
        return NSLocalizedString("model.chatgpt.subtitle", value: "Import your ChatGPT account to use GPT models directly without an API key.", comment: "ChatGPT account subtitle")
    }

    private func loadStatus() async {
        let rt = runtime
        let fetched = await Task.detached(priority: .userInitiated) {
            try? rt.chatgptPlanStatus()
        }.value
        if let fetched {
            status = fetched
            if fetched.state == "pending" {
                beginPolling()
            }
        }
    }

    private func startSignIn() {
        isBusy = true
        errorMessage = nil
        let rt = runtime
        Task {
            do {
                let next = try await Task.detached(priority: .userInitiated) {
                    try rt.chatgptPlanAction("start")
                }.value
                status = next
                isBusy = false
                if let raw = next.authorizationUrl, let url = URL(string: raw),
                   let scheme = url.scheme?.lowercased(), scheme == "https" {
                    await UIApplication.shared.open(url)
                }
                beginPolling()
            } catch {
                isBusy = false
                errorMessage = error.localizedDescription
            }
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
                let latest = await Task.detached(priority: .utility) {
                    try? rt.chatgptPlanStatus()
                }.value
                guard let latest else { continue }
                status = latest
                if latest.state != "pending" {
                    if let err = latest.error, !err.isEmpty {
                        errorMessage = err
                    }
                    return
                }
            }
        }
    }

    private func cancelSignIn() {
        pollTask?.cancel()
        let attemptId = status?.attemptId
        let rt = runtime
        Task {
            let next = await Task.detached(priority: .userInitiated) {
                try? rt.chatgptPlanAction("cancel", attemptId: attemptId)
            }.value
            if let next { status = next }
        }
    }

    private func refreshModels() {
        isBusy = true
        errorMessage = nil
        let rt = runtime
        Task {
            do {
                let next = try await Task.detached(priority: .userInitiated) {
                    try rt.chatgptPlanAction("refresh-models")
                }.value
                status = next
                isBusy = false
            } catch {
                isBusy = false
                errorMessage = error.localizedDescription
            }
        }
    }

    private func signOut() {
        isBusy = true
        errorMessage = nil
        pollTask?.cancel()
        let rt = runtime
        Task {
            do {
                let next = try await Task.detached(priority: .userInitiated) {
                    try rt.chatgptPlanAction("disconnect")
                }.value
                status = next
                isBusy = false
            } catch {
                isBusy = false
                errorMessage = error.localizedDescription
            }
        }
    }
}

#Preview {
    ModelsView()
        .environmentObject(ServiceContainer())
}

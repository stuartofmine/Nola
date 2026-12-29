// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

struct ChatMoreSettingsSheet: View {
    @Environment(\.dismiss) private var dismiss

    let selectedModel: ModelInfo?
    let contextUsage: ConversationContextUsage?
    let hostComputerUseStatus: WebAgentProvider.HostComputerUseStatus?
    let hostNativeBrowserStatus: WebAgentProvider.HostNativeBrowserStatus?
    let conversationGenerationOverride: IOSConversationGenerationOverride
    let onSaveGenerationOverride: (IOSConversationGenerationOverride, IOSConversationGenerationOverride) throws -> Void
    @Binding var hybridDeviceToolsEnabled: Bool
    @Binding var hybridFilesEnabled: Bool
    @Binding var hybridClipboardEnabled: Bool
    @Binding var hybridLocationEnabled: Bool
    @Binding var hybridCalendarEnabled: Bool
    @Binding var enableRetrieval: Bool
    @Binding var permissionMode: IOSPermissionMode
    @Binding var autoCompactTriggerPercent: Int
    @Binding var responseStyle: PromptResponseStyle?
    let onOpenContextSettings: () -> Void
    let onOpenSkillLibrary: () -> Void
    let onForgetHostPairing: (IOSHostPairingTarget) throws -> Void
    var promptTemplates: [PromptTemplate] = []
    var selectedPromptTemplateID: UUID? = nil
    var onSelectPromptTemplate: (UUID?) throws -> Void = { _ in }
    var embeddedInNavigationStack: Bool = false
    var contextDestination: (() -> AnyView)? = nil
    var skillLibraryDestination: (() -> AnyView)? = nil
    var onDismissSheet: (() -> Void)? = nil
    var executionBackendPicker: AnyView? = nil

    @State private var hostCheck: (url: URL, pairing: IOSHostPairingTarget?)?
    @State private var pairingToForget: IOSHostPairingTarget?
    @State private var statusMessage: String?
    @State private var errorMessage: String?
    @State private var showPersonalIntelligence = false
    @State private var showContextDestination = false
    @State private var showSkillLibraryDestination = false
    @State private var generationEditorPreventsDismiss = false
    @State private var generationEditorActive = false

    private func tr(_ key: String, _ value: String, comment: String) -> String {
        NSLocalizedString(key, value: value, comment: comment)
    }

    private func hostDisplayName(_ url: URL) -> String {
        if let profile = IOSPairedHostRoster.profile(forBaseURL: url.absoluteString) {
            return profile.computerName
        }
        if AppleHostConnectionSetup.isRelayLogicalOrigin(url) {
            return String(localized: "model.center.host_models")
        }
        guard let host = url.host, !host.isEmpty else { return url.absoluteString }
        return url.port.map { "\(host):\($0)" } ?? host
    }

    var body: some View {
        Form {
            Group {
                conversationSection
                if selectedModel?.isWebBackend != true { modelParametersSection }
                executionSection
                intelligenceSection
                globalSection
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .interactiveDismissDisabled(generationEditorPreventsDismiss)
        .navigationTitle(tr("chat.more_settings.title", "Conversation Settings", comment: "Chat more settings sheet title"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if !generationEditorActive && !embeddedInNavigationStack {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.close) { guard !generationEditorPreventsDismiss else { return }; dismiss() }
                        .disabled(generationEditorPreventsDismiss).accessibilityIdentifier("chat-settings-close")
                }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) { settingsStatusBanner }
        .task(id: selectedModel?.baseURL) {
            hostCheck = nil
            guard let model = selectedModel, model.isWebBackend,
                  let rawURL = model.baseURL, let url = URL(string: rawURL) else { return }
            let target = await Task.detached(priority: .userInitiated) {
                model.pairedHostConnection.map { IOSHostPairingTarget(url: $0.baseURL, hostID: $0.hostID) }
            }.value
            guard !Task.isCancelled else { return }
            hostCheck = (url, target)
        }
        .task(id: statusMessage) {
            guard statusMessage != nil else { return }
            try? await Task.sleep(for: .seconds(2.6))
            guard !Task.isCancelled else { return }
            withAnimation(.easeOut(duration: 0.18)) { statusMessage = nil }
        }
        .navigationDestination(isPresented: $showPersonalIntelligence) { PersonalIntelligenceDashboardView(embedded: true) }
        .navigationDestination(isPresented: $showContextDestination) { if let contextDestination { contextDestination() } }
        .navigationDestination(isPresented: $showSkillLibraryDestination) { if let skillLibraryDestination { skillLibraryDestination() } }
    }

    private var conversationSection: some View {
        Section {
            Picker(tr("chat.more_settings.response_style", "Response style", comment: "Response style picker title"), selection: $responseStyle) {
                Text(tr("chat.style.inherit_model", "Use model default", comment: "Inherit model response style")).tag(Optional<PromptResponseStyle>.none)
                ForEach(PromptResponseStyle.allCases) { style in Text(style.displayName).tag(Optional(style)) }
            }
            .pickerStyle(.menu)
            Toggle(tr("chat.more_settings.retrieval", "Search connected knowledge", comment: "Conversation retrieval toggle"), isOn: $enableRetrieval)
            Picker(tr("chat.more_settings.permission_mode", "Permission mode", comment: "Permission mode picker title"), selection: $permissionMode) {
                ForEach(IOSPermissionMode.allCases) { mode in Text(mode.title).tag(mode) }
            }
            Button {
                if contextDestination != nil { showContextDestination = true } else { onOpenContextSettings() }
            } label: {
                HStack(spacing: 12) {
                    settingsIcon("nola-overview")
                    VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
                        Text(tr("chat.more_settings.scope.current", "Context and memory", comment: "Current conversation settings entry")).foregroundStyle(.primary)
                        if let contextUsage, contextUsage.hasCommittedTokenTotals {
                            let estimate = contextUsage.contextIsEstimated ? "≈ " : ""
                            let prompt = ApplePromptUsage(used: contextUsage.totalTokens, limit: contextUsage.estimatedTokenLimit)
                            Text(verbatim: "\(estimate)\(prompt.ratio) · \(prompt.percentText)")
                                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                            ProgressView(value: prompt.fraction)
                                .tint(contextUsage.percentage >= autoCompactTriggerPercent ? DesignTokens.warningColor : DesignTokens.primaryColor)
                        }
                    }
                    Image("nola-chevron").renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 14, height: 14).foregroundStyle(.tertiary).accessibilityHidden(true)
                }
                .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading).contentShape(Rectangle())
            }
            .accessibilityIdentifier("chat.more_settings.context")
        } header: {
            HStack {
                Text("chat.more_settings.conversation.header").fixedSize(horizontal: true, vertical: false)
                Spacer()
                if let selectedModel {
                    Text(verbatim: selectedModel.name).textCase(nil).foregroundStyle(.primary)
                        .lineLimit(2).multilineTextAlignment(.trailing).truncationMode(.middle)
                }
            }
        } footer: {
            Text(permissionMode.detail)
        }
    }

    private func settingsIcon(_ name: String) -> some View {
        Image(name).renderingMode(.template).resizable().scaledToFit()
            .frame(width: 21, height: 21).foregroundStyle(DesignTokens.primaryColor)
            .accessibilityHidden(true)
    }

    private var intelligenceSection: some View {
        Section {
            Button { showPersonalIntelligence = true } label: {
                Label { Text("chat.more_settings.scope.intelligence").foregroundStyle(.primary) } icon: { settingsIcon("nola-brain") }
            }
            Button {
                if skillLibraryDestination != nil { showSkillLibraryDestination = true } else { onOpenSkillLibrary() }
            } label: {
                Label { Text("chat.more_settings.scope.skills").foregroundStyle(.primary) } icon: { settingsIcon("nola-puzzle") }
            }
        } header: {
            Text(tr("chat.more_settings.intelligence.header", "Intelligence and knowledge", comment: "Intelligence section header"))
        } footer: {
            Text(tr("chat.more_settings.intelligence.footer", "Personal intelligence learns across conversations. Skills are reusable capabilities available throughout the app.", comment: "Intelligence section footer"))
        }
    }

    private var globalSection: some View {
        Section {
            NavigationLink { IOSPermissionsAndDataView() } label: {
                Label {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(tr("settings.navigation.permissionsAndData", "Permissions & Data", comment: "Permissions and data settings entry")).foregroundStyle(.primary)
                        Text(tr("chat.more_settings.permissions_and_data.hint", "Manage global trust tiers, PII redaction, tool policies, and saved rules.", comment: "Permissions and data redirect hint"))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                } icon: { settingsIcon("nola-shield") }
            }
            .accessibilityIdentifier("chat.more_settings.permissions_and_data")

            Button {
                if let onDismissSheet { onDismissSheet() } else { dismiss() }
                NotificationCenter.default.post(name: .nolaOpenSettingsTab, object: nil)
            } label: {
                Label { Text("chat.more_settings.scope.global").foregroundStyle(.primary) } icon: { settingsIcon("nola-settings") }
            }
        } header: {
            Text(tr("chat.more_settings.global.header", "Security & global settings", comment: "Global security and settings section header"))
        } footer: {
            Text("chat.more_settings.immediate_changes")
        }
    }

    @ViewBuilder
    private var settingsStatusBanner: some View {
        if let message = errorMessage ?? statusMessage, !message.isEmpty {
            HStack(spacing: 10) {
                Image(systemName: errorMessage == nil ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .foregroundStyle(errorMessage == nil ? DesignTokens.successColor : DesignTokens.dangerColor)
                Text(message).font(.footnote.weight(.medium)).foregroundStyle(.primary).frame(maxWidth: .infinity, alignment: .leading)
                Button { errorMessage = nil; statusMessage = nil } label: {
                    Image(systemName: "xmark").font(.caption.weight(.bold)).foregroundStyle(DesignTokens.secondaryContentColor).frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain).accessibilityLabel(L10n.close)
            }
            .padding(.horizontal, 16).padding(.vertical, 10).background(DesignTokens.surfaceColor)
            .overlay(alignment: .top) { NolaDivider() }
            .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }

    private var modelParametersSection: some View {
        Section {
            if let selectedModel {
                if !selectedModel.isLocal {
                    NavigationLink {
                        IOSConversationGenerationSettingsView(
                            model: selectedModel,
                            initialOverride: conversationGenerationOverride,
                            preventsSheetDismiss: $generationEditorPreventsDismiss,
                            editorActive: $generationEditorActive,
                            onSave: onSaveGenerationOverride
                        )
                    } label: {
                        Label {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(tr("chat.more_settings.conversation_model_limits", "Conversation model limits", comment: "Per-conversation model parameter editor"))
                                if conversationGenerationOverride.isEmpty {
                                    Text("chat.style.inherit_model").font(.subheadline).foregroundStyle(.secondary)
                                } else {
                                    VStack(spacing: 2) {
                                        if let window = conversationGenerationOverride.maxContextLength {
                                            LabeledContent("model.parameters.max_context_length", value: window.formatted())
                                        }
                                        if let output = conversationGenerationOverride.maxOutputTokens {
                                            LabeledContent("model.parameters.max_output_tokens", value: output.formatted())
                                        }
                                    }
                                    .font(.subheadline).foregroundStyle(.secondary).monospacedDigit()
                                }
                            }
                        } icon: { settingsIcon("nola-tune") }
                    }
                    .accessibilityIdentifier("chat-conversation-model-limits")
                }
                NavigationLink {
                    ModelParametersView(modelID: selectedModel.id, displayName: selectedModel.name, isLocal: selectedModel.isLocal).id(selectedModel.id)
                } label: {
                    Label {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(tr("chat.more_settings.model_output.advanced", "Advanced model defaults", comment: "Advanced model defaults entry"))
                            Text(selectedModel.name).font(.caption).foregroundStyle(.secondary)
                        }
                    } icon: { settingsIcon("nola-models") }
                }
                .accessibilityIdentifier("chat-model-defaults")
            } else {
                Text(tr("chat.more_settings.model.not_selected", "No model selected", comment: "Fallback label when no model is selected")).foregroundStyle(.secondary)
            }
        } header: {
            Text(tr("chat.more_settings.model_output.header", "Model", comment: "Global model output section header"))
        } footer: {
            if let selectedModel, !selectedModel.isLocal {
                Text(tr("chat.more_settings.model_output.scoped_footer", "Conversation limits affect only this conversation; advanced defaults apply to every conversation using the model.", comment: "Distinguishes session overrides from global model defaults"))
            } else if selectedModel != nil {
                Text(tr("chat.more_settings.model_output.footer", "Advanced defaults are saved for the selected model and apply to every conversation using it.", comment: "Section footer for model and output settings"))
            }
        }
    }

    private var executionSection: some View {
        Section {
            if selectedModel?.isWebBackend == true {
                Text(String(localized: "execution.scope.host")).font(.callout).foregroundStyle(.primary)
                if let rawURL = selectedModel?.baseURL, let url = URL(string: rawURL), hostCheck?.url == url {
                    let verified = hostCheck?.pairing != nil
                    HStack(alignment: .center, spacing: 12) {
                        Image(systemName: verified ? "desktopcomputer.and.macbook" : "exclamationmark.triangle")
                            .font(.system(size: 17, weight: .semibold)).foregroundStyle(verified ? DesignTokens.successColor : DesignTokens.warningColor)
                            .frame(width: 38, height: 38)
                            .background((verified ? DesignTokens.successColor : DesignTokens.warningColor).opacity(0.10), in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                        VStack(alignment: .leading, spacing: 3) {
                            Text(hostDisplayName(url)).font(.subheadline.weight(.semibold)).lineLimit(1)
                            Text(iosTransportTitle(IOSPairedHostRoster.transportLabel(for: url)))
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer(minLength: 6)
                        Label(
                            verified ? tr("chat.host_pairing.verified", "Verified", comment: "Verified host identity status") : tr("chat.host_pairing.unverified", "Not verified", comment: "Unverified host identity status"),
                            systemImage: verified ? "checkmark.shield.fill" : "exclamationmark.shield"
                        )
                        .font(.caption.weight(.semibold)).foregroundStyle(verified ? DesignTokens.successColor : DesignTokens.warningColor)
                    }
                    .padding(.vertical, 6).listRowSeparator(.hidden).accessibilityElement(children: .combine).accessibilityIdentifier("chat.host.connection.summary")
                }
                if let pairing = hostCheck?.pairing, selectedModel?.baseURL.flatMap(URL.init(string:)) == pairing.url {
                    if let executionBackendPicker { executionBackendPicker }
                    Toggle(tr("chat.more_settings.hybrid_device_tools", "Allow host to request device tools", comment: "Hybrid device tools toggle"), isOn: $hybridDeviceToolsEnabled)
                        .accessibilityIdentifier("chat.host.device_tools")
                    Text(tr("chat.more_settings.hybrid_device_tools.hint", "Each request still requires approval. Device results may be returned to this host session only.", comment: "Hybrid device tools toggle hint"))
                        .font(.subheadline).foregroundStyle(.primary)
                    if hybridDeviceToolsEnabled {
                        Toggle(isOn: $hybridFilesEnabled) { Label(tr("chat.hybrid.files", "Selected files", comment: "Hybrid files capability"), systemImage: "doc") }
                        Toggle(isOn: $hybridClipboardEnabled) { Label(tr("chat.hybrid.clipboard", "Clipboard", comment: "Hybrid clipboard capability"), systemImage: "doc.on.clipboard") }
                        Toggle(isOn: $hybridLocationEnabled) { Label(tr("chat.hybrid.location", "Approximate location", comment: "Hybrid location capability"), systemImage: "location") }
                        Toggle(isOn: $hybridCalendarEnabled) { Label(tr("chat.hybrid.calendar", "Calendar", comment: "Hybrid calendar capability"), systemImage: "calendar") }
                        Text(tr("chat.hybrid.capabilities.hint", "Only selected capabilities are shown to the host model. Every action still requires confirmation.", comment: "Hybrid capability list hint"))
                            .font(.subheadline).foregroundStyle(.primary)
                    }
                    Button(role: .destructive) { pairingToForget = pairing } label: {
                        Label(tr("chat.host_pairing.forget", "Forget host pairing", comment: "Forget paired host action"), systemImage: "xmark.shield")
                    }
                    .tint(.red)
                    .accessibilityIdentifier("chat.host_pairing.forget")
                    .confirmationDialog(tr("chat.host_pairing.forget.confirm.title", "Forget this host pairing?", comment: "Forget pairing confirmation title"),
                                        isPresented: Binding(get: { pairingToForget != nil }, set: { if !$0 { pairingToForget = nil } }),
                                        titleVisibility: .visible, presenting: pairingToForget) { target in
                        Button(tr("chat.host_pairing.forget.confirm.action", "Forget pairing", comment: "Confirm forget pairing action"), role: .destructive) {
                            do {
                                try onForgetHostPairing(target)
                                hostCheck = (target.url, nil)
                            } catch { errorMessage = error.localizedDescription }
                        }
                        .accessibilityIdentifier("chat.host_pairing.forget.confirm.action")
                        Button(tr("common.cancel", "Cancel", comment: "Cancel action"), role: .cancel) {}
                    } message: { _ in
                        Text(tr("chat.host_pairing.forget.confirm.message", "Nola will clear the trusted host identity. Conversations remain on this device.", comment: "Forget pairing confirmation message"))
                    }
                } else if let check = hostCheck, selectedModel?.baseURL.flatMap(URL.init(string:)) == check.url {
                    Text(String(localized: "chat.host.reconnect_bound")).font(.callout).foregroundStyle(.primary)
                }
            }
            Picker(tr("chat.more_settings.auto_compact_trigger", "Auto-compact trigger", comment: "Auto-compact threshold setting"),
                   selection: $autoCompactTriggerPercent) {
                ForEach(CorePresentationPolicy.compactionChoices(including: autoCompactTriggerPercent), id: \.self) { pct in
                    Text(verbatim: "\(pct)%").tag(pct)
                }
            }
            .pickerStyle(.menu)
            .accessibilityIdentifier("chat.preferences.compaction")
            if let s = hostComputerUseStatus {
                hostStatusBlock(
                    title: tr("chat.more_settings.computer_use.title", "Computer-use host", comment: "Computer-use host status title"),
                    status: s.feature_enabled == false ? tr("chat.more_settings.computer_use.disabled", "Disabled on host", comment: "Computer-use disabled status")
                        : s.token_configured == false ? tr("chat.more_settings.computer_use.not_configured", "Host token not configured", comment: "Computer-use token missing status")
                        : s.connected == true ? tr("chat.more_settings.computer_use.connected", "Connected", comment: "Computer-use connected status")
                        : tr("chat.more_settings.computer_use.disconnected", "Desktop host not connected", comment: "Computer-use disconnected status"),
                    capacityTitle: tr("chat.more_settings.computer_use.capacity", "Desktop tools", comment: "Computer-use tool capacity title"),
                    capacityValue: String(format: tr("chat.more_settings.computer_use.capacity_format", "%d hosts • %d tools", comment: "Computer-use host and tool count format"), s.hosts?.count ?? 0, s.tools?.count ?? 0),
                    hostID: s.hosts?.first?.host_id
                )
            }
            if let s = hostNativeBrowserStatus {
                hostStatusBlock(
                    title: tr("chat.more_settings.native_browser.title", "Native Chrome", comment: "Native browser status title"),
                    status: s.token_configured == false ? tr("chat.more_settings.native_browser.not_configured", "Native browser token not configured", comment: "Native browser token missing status")
                        : s.connected == true ? tr("chat.more_settings.native_browser.connected", "Connected", comment: "Native browser connected status")
                        : tr("chat.more_settings.native_browser.disconnected", "No Chrome bridge connected", comment: "Native browser disconnected status"),
                    capacityTitle: tr("chat.more_settings.native_browser.capacity", "Chrome bridge", comment: "Native browser bridge queue title"),
                    capacityValue: String(format: tr("chat.more_settings.native_browser.capacity_format", "%d hosts • %d pending • %d in flight", comment: "Native browser bridge queue format"), s.hosts?.count ?? 0, s.pending_commands ?? 0, s.in_flight_commands ?? 0),
                    hostID: s.hosts?.first?.host_id
                )
            }
        } header: {
            Text(tr("chat.more_settings.execution.header", "Connections and execution · Global", comment: "Global execution and host section header"))
        } footer: {
            Text(tr("chat.more_settings.execution.footer", "Execution settings apply across conversations using this model; each protected action still follows its permission policy.", comment: "Section footer for agent execution"))
        }
    }

    private func hostStatusBlock(title: String, status: String, capacityTitle: String, capacityValue: String, hostID: String?) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            settingValueRow(title: title, value: status)
            settingValueRow(title: capacityTitle, value: capacityValue)
            if let hostID { Text(hostID).font(.caption).foregroundColor(.secondary).lineLimit(1).truncationMode(.middle) }
        }
        .padding(.vertical, 4)
    }

    private func settingValueRow(title: String, value: String) -> some View {
        HStack { Text(title); Spacer(); Text(value).font(.caption).foregroundColor(.secondary) }
    }


}

nonisolated struct IOSConversationGenerationDraft: Equatable {
    var contextEnabled: Bool
    var outputEnabled: Bool
    var contextText: String
    var outputText: String

    private var context: Int? { contextEnabled ? ModelParameterNumberParser.integer(contextText) : nil }
    private var output: Int? { outputEnabled ? ModelParameterNumberParser.integer(outputText) : nil }

    func invalidContext(inheriting defaults: ModelParameters? = nil) -> Bool {
        let number = contextEnabled ? context : defaults?.maxContextLength
        return number.map { !ModelParameterLimits.remoteContextTokens.contains($0) } ?? contextEnabled
    }

    func invalidOutput(inheriting defaults: ModelParameters? = nil) -> Bool {
        let number = outputEnabled ? output : defaults?.maxOutputTokens
        return number.map { !ModelParameterLimits.outputTokens.contains($0) } ?? outputEnabled
    }

    var value: IOSConversationGenerationOverride? {
        guard !invalidContext(), !invalidOutput() else { return nil }
        return .init(maxContextLength: context, maxOutputTokens: output)
    }

    init(_ value: IOSConversationGenerationOverride) {
        contextEnabled = value.maxContextLength != nil
        outputEnabled = value.maxOutputTokens != nil
        contextText = value.maxContextLength.map(String.init) ?? ""
        outputText = value.maxOutputTokens.map(String.init) ?? ""
    }
}

private struct IOSConversationGenerationSettingsView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let model: ModelInfo
    let initialOverride: IOSConversationGenerationOverride
    let onSave: (IOSConversationGenerationOverride, IOSConversationGenerationOverride) throws -> Void
    @Binding private var preventsSheetDismiss: Bool
    @Binding private var editorActive: Bool
    @State private var modelSnapshot: ModelParametersStore.ParameterSnapshot?
    @State private var modelRevision = 0
    @State private var loadedModelRevision: Int?
    @State private var loadFailed = false
    @State private var baseline: IOSConversationGenerationOverride
    @State private var editor: IOSConversationGenerationDraft
    @State private var errorMessage: String?
    @State private var showDiscardConfirmation = false
    private enum LimitField: Hashable { case context, output }
    @FocusState private var limitField: LimitField?

    init(model: ModelInfo, initialOverride: IOSConversationGenerationOverride, preventsSheetDismiss: Binding<Bool>, editorActive: Binding<Bool>, onSave: @escaping (IOSConversationGenerationOverride, IOSConversationGenerationOverride) throws -> Void) {
        self.model = model; self.initialOverride = initialOverride; self.onSave = onSave
        _preventsSheetDismiss = preventsSheetDismiss; _editorActive = editorActive
        _baseline = State(initialValue: initialOverride)
        _editor = State(initialValue: IOSConversationGenerationDraft(initialOverride))
    }

    private var hasChanges: Bool { editor.value != baseline }
    private var defaults: ModelParameters? { modelSnapshot?.parameters }
    private var invalidContext: Bool { editor.invalidContext(inheriting: defaults) }
    private var invalidOutput: Bool { editor.invalidOutput(inheriting: defaults) }

    private var validationMessage: String? {
        guard !invalidContext, !invalidOutput, let value = editor.value,
              let modelSnapshot, loadedModelRevision == modelRevision else { return nil }
        let effective = value.applying(to: modelSnapshot.parameters)
        do { try modelSnapshot.validateForSave(effective) }
        catch { return error.localizedDescription }
        return nil
    }

    private var canSave: Bool {
        hasChanges && !invalidContext && !invalidOutput && modelSnapshot != nil
            && loadedModelRevision == modelRevision && validationMessage == nil
    }

    private func refreshBaselineIfClean() {
        guard !hasChanges else { return }
        errorMessage = nil
        guard initialOverride != baseline else { return }
        baseline = initialOverride
        editor = IOSConversationGenerationDraft(initialOverride)
    }

    var body: some View {
        Form {
            Group {
                Section {
                    limit(String(localized: "model.parameters.max_context_length"), .context, ModelParameterLimits.remoteContextTokens,
                          enabled: $editor.contextEnabled, text: $editor.contextText, inherited: defaults?.maxContextLength)
                    limit(String(localized: "model.parameters.max_output_tokens"), .output, ModelParameterLimits.outputTokens,
                          enabled: $editor.outputEnabled, text: $editor.outputText, inherited: defaults?.maxOutputTokens)
                    if let validationMessage {
                        Text(validationMessage)
                            .font(.callout).foregroundStyle(DesignTokens.dangerColor).accessibilityIdentifier("conversation-model-limits-validation-error")
                    }
                    if loadFailed {
                        Text("settings.preference.read_failed").foregroundStyle(DesignTokens.dangerColor)
                        Button("common.retry") { modelRevision &+= 1 }
                    } else if loadedModelRevision != modelRevision {
                        ProgressView()
                    }
                } footer: {
                    Text(NSLocalizedString("chat.more_settings.conversation_model_limits_footer", value: "Unset limits inherit this model's defaults. These values affect only this conversation and model.", comment: "Per-conversation model limits scope"))
                }
                if let errorMessage { Section { Text(errorMessage).foregroundStyle(DesignTokens.dangerColor) } }
                if editor.contextEnabled || editor.outputEnabled {
                    Section {
                        Button("chat.style.inherit_model") {
                            limitField = nil
                            editor = IOSConversationGenerationDraft(.init())
                        }
                        .accessibilityIdentifier("conversation-model-limits-inherit")
                    }
                }
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .scrollDismissesKeyboard(.interactively)
        .nolaKeyboardDismiss(visible: limitField != nil, id: "conversation-model-limits-done") { limitField = nil }
        .navigationTitle(model.name)
        .navigationBarBackButtonHidden(hasChanges)
        .interactiveDismissDisabled(hasChanges)
        .onChange(of: hasChanges, initial: true) { _, changed in
            preventsSheetDismiss = changed
            if !changed { refreshBaselineIfClean() }
        }
        .onAppear { editorActive = true }
        .onChange(of: initialOverride) { _, _ in refreshBaselineIfClean() }
        .onCoreChange([.models]) { modelRevision &+= 1 }
        .task(id: modelRevision) {
            let modelID = model.id, revision = modelRevision
            let store = ModelParametersStore.shared
            loadedModelRevision = nil
            loadFailed = false
            do {
                let current = try await Task.detached(priority: .userInitiated) {
                    try store.parameterSnapshot(for: modelID)
                }.value
                guard !Task.isCancelled, revision == modelRevision else { return }
                modelSnapshot = current
                loadedModelRevision = revision
            } catch {
                if !Task.isCancelled, revision == modelRevision { loadFailed = true }
            }
        }
        .onDisappear { editorActive = false; preventsSheetDismiss = false }
        .confirmationDialog(NSLocalizedString("common.discard_changes", value: "Discard Changes?", comment: "Discard changes confirmation"), isPresented: $showDiscardConfirmation, titleVisibility: .visible) {
            Button(L10n.commonSave, action: persist).disabled(!canSave)
            Button(NSLocalizedString("model.parameters.discard.action", value: "Discard Changes", comment: "Discard model parameter changes action"), role: .destructive) { preventsSheetDismiss = false; dismiss() }
            Button(L10n.cancel, role: .cancel) {}
        }
        .toolbar {
            if hasChanges {
                ToolbarItem(placement: .cancellationAction) {
                    Button { showDiscardConfirmation = true } label: { Label(L10n.commonBack, systemImage: "chevron.backward") }
                        .accessibilityIdentifier("conversation-model-limits-back")
                }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button(L10n.commonSave, action: persist)
                    .disabled(!canSave).accessibilityIdentifier("conversation-model-limits-save")
            }
        }
    }

    @ViewBuilder
    private func limit(_ label: String, _ field: LimitField, _ range: ClosedRange<Int>,
                       enabled: Binding<Bool>, text: Binding<String>, inherited: Int?) -> some View {
        let invalid = field == .context ? invalidContext : invalidOutput
        let selection = Binding(get: { enabled.wrappedValue }, set: { isOn in
            enabled.wrappedValue = isOn
            if isOn {
                if text.wrappedValue.isEmpty, let inherited { text.wrappedValue = String(inherited) }
                limitField = field
            } else {
                text.wrappedValue = ""
                if limitField == field { limitField = nil }
            }
        })
        Toggle(isOn: selection) {
            HStack {
                Text(label)
                Spacer(minLength: 4)
                if !enabled.wrappedValue, let inherited {
                    Text(inherited, format: .number).monospacedDigit().foregroundStyle(.secondary)
                }
            }
        }
        .toggleStyle(NolaFullRowToggleStyle())
        .listRowInsets(EdgeInsets(top: 4, leading: 16, bottom: 4, trailing: 16))
        .accessibilityIdentifier(field == .context ? "conversation-context-toggle" : "conversation-output-toggle")
        if enabled.wrappedValue || invalid {
            let hint = String.localizedStringWithFormat(String(localized: "model.parameters.token_range"), range.lowerBound, range.upperBound)
            let layout = dynamicTypeSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4))
                : AnyLayout(HStackLayout(spacing: 8))
            layout {
                if enabled.wrappedValue {
                    TextField("", text: text)
                        .keyboardType(.numberPad)
                        .focused($limitField, equals: field)
                        .monospacedDigit()
                        .foregroundStyle(invalid ? DesignTokens.dangerColor : Color.primary)
                        .frame(minWidth: 90)
                        .accessibilityLabel(Text(label))
                        .accessibilityIdentifier(field == .context ? "conversation-context-limit" : "conversation-output-limit")
                }
                HStack(spacing: 4) {
                    Image(systemName: "exclamationmark.circle.fill")
                        .foregroundStyle(DesignTokens.dangerColor).opacity(invalid ? 1 : 0).accessibilityHidden(true)
                    if invalid {
                        let message = String(format: String(localized: "%@ must be between %@ and %@.", table: "ModelCenter"),
                                             label, range.lowerBound.formatted(), range.upperBound.formatted())
                        Text(hint).foregroundStyle(DesignTokens.dangerColor)
                            .accessibilityLabel(message)
                            .accessibilityIdentifier(field == .output && invalidContext ? "conversation-output-limit-error" : "conversation-model-limits-validation-error")
                    } else {
                        Text(hint).foregroundStyle(.secondary)
                    }
                }
                .font(.footnote)
                .fixedSize(horizontal: false, vertical: true).layoutPriority(1)
            }
        }
    }

    private func persist() {
        guard canSave, let value = editor.value else { return }
        limitField = nil
        do { try onSave(value, baseline); preventsSheetDismiss = false; dismiss() }
        catch IOSApplicationRuntimeError.revisionConflict { errorMessage = String(localized: "model.parameters.changed_elsewhere") }
        catch { errorMessage = error.localizedDescription }
    }
}

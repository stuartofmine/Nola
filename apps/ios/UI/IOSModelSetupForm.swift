// SPDX-License-Identifier: Apache-2.0
import SwiftUI

/// The model center keeps this draft alive when its pager releases an offscreen form.
struct IOSModelSetupDraft {
    var endpoint = ""
    var secret = ""
    var modelID = "" {
        didSet { modelFromList = false }
    }
    private(set) var modelFromList = false
    mutating func pickModel(_ id: String) {
        modelID = id
        modelFromList = true
    }

    var name = ""
    var wire = "chat_completions"
    var savedModel: ModelInfo?

    var hasChanges: Bool {
        !endpoint.isEmpty || !secret.isEmpty || !modelID.isEmpty || !name.isEmpty
            || wire != "chat_completions" || savedModel != nil
    }
}

private extension ModelWireProtocol {
    var menuTitle: String {
        switch self {
        case .chatCompletions: "Chat Completions"
        case .responses: "Responses"
        case .anthropic: "Anthropic Messages"
        case .gemini: "Google Gemini"
        }
    }
}

struct IOSModelSetupForm: View {
    let service: IOSModelConnectionService
    @Binding var draft: IOSModelSetupDraft
    let onSaved: (ModelInfo) -> Void
    private enum Field: Hashable { case endpoint, key, model, name }
    @Environment(\.colorScheme) private var colorScheme
    @FocusState private var focusedField: Field?
    @State private var showsAdvanced = false
    @State private var showSecret = false
    @State private var clearedDraftKey = false
    @State private var error: String?
    @State private var busy = false
    @State private var discoveredModels: [AppleModelCatalogDiscovery.Model] = []
    @State private var discoveryTask: Task<Void, Never>?
    @State private var discovering = false
    @State private var discoveryAttempt: UUID?
    private var discoveryRoute: [String] { [draft.endpoint, draft.secret, draft.wire, draft.name] }

    @State private var presets: [AppleModelProviderPreset] = []
    @State private var presetLoadFailed = false
    @State private var presetAttempt = 0

    private var selectedPreset: AppleModelProviderPreset? {
        let address = draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        return presets.first { !$0.isCustom && $0.endpoint == address && $0.wire == draft.wire }
    }
    private var needsKey: Bool {
        draft.savedModel == nil && selectedPreset?.requiresAPIKey == true && draft.secret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private var keyHint: String {
        selectedPreset?.requiresAPIKey == true ? String(localized: "model.setup.api_key") : String(localized: "model.setup.key_hint")
    }

    private var saveDisabled: Bool {
        busy || needsKey || draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || draft.modelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    @ViewBuilder
    private var providerPicker: some View {
        if presetLoadFailed {
            VStack(alignment: .leading, spacing: 8) {
                Text("model.setup.presets_unavailable").font(.subheadline)
                Button("common.retry") { presetAttempt += 1 }.frame(minHeight: 44)
            }
        } else {
            Menu {
                ForEach(presets) { preset in
                    let title = preset.isCustom ? String(localized: "model.setup.preset.custom") : preset.title
                    Button { applyPreset(preset) } label: {
                        if preset.id == selectedPreset?.id || (preset.isCustom && selectedPreset == nil && !draft.endpoint.isEmpty) {
                            Label(title, systemImage: "checkmark")
                        } else { Text(title) }
                    }
                    .accessibilityIdentifier("model.setup.preset.\(preset.id)")
                }
            } label: {
                HStack(spacing: 10) {
                    Text("model.setup.step_provider").font(.subheadline.weight(.semibold))
                    Spacer(minLength: 4)
                    if presets.isEmpty {
                        ProgressView().controlSize(.small)
                    } else {
                        Text(selectedPreset?.title ?? String(localized: "model.setup.preset.custom"))
                            .multilineTextAlignment(.trailing)
                        Image(systemName: "chevron.up.chevron.down").font(.footnote.weight(.semibold))
                    }
                }
                .foregroundStyle(DesignTokens.contentColor)
                .padding(.horizontal, 14)
                .frame(maxWidth: .infinity, minHeight: 48)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .contentShape(Rectangle())
            }
            .disabled(presets.isEmpty || busy || draft.savedModel != nil)
            .accessibilityIdentifier("model.setup.provider")
        }
    }

    private func changeEndpoint(_ value: String) {
        guard value != draft.endpoint else { return }
        if draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines) != value.trimmingCharacters(in: .whitespacesAndNewlines) {
            clearSuggestedModel()
            if selectedPreset?.defaultName == draft.name { draft.name = "" }
            if !draft.secret.isEmpty {
                draft.secret = ""
                clearedDraftKey = true
            }
        }
        showSecret = false
        draft.endpoint = value
    }

    private func clearSuggestedModel() {
        if draft.modelFromList { draft.modelID = "" }
        cancelDiscovery()
        discoveredModels = []
    }

    private func applyPreset(_ preset: AppleModelProviderPreset) {
        error = nil
        let previous = selectedPreset
        if preset.isCustom && previous == nil {
            focusedField = .endpoint
            return
        }
        if previous?.id != preset.id {
            let useDefaultName = draft.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || previous?.defaultName == draft.name
            if draft.endpoint == preset.endpoint && draft.wire != preset.wire { clearSuggestedModel() }
            changeEndpoint(preset.endpoint)
            draft.wire = preset.wire
            if useDefaultName { draft.name = preset.defaultName }
        }
        focusedField = preset.isCustom ? .endpoint : preset.requiresAPIKey ? .key : .model
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            providerPicker
            Text("model.setup.endpoint_title")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.primary)

            field(NSLocalizedString("model.connections.name", comment: "Connection name"), focused: focusedField == .name) {
                TextField(NSLocalizedString("model.setup.name_hint", value: "Optional connection name", comment: "Optional connection name"), text: $draft.name)
                    .focused($focusedField, equals: .name)
                    .submitLabel(.next).onSubmit { focusedField = .endpoint }
                    .accessibilityIdentifier("model.setup.name")
            }

            field(NSLocalizedString("model.connections.endpoint", comment: "API address"), focused: focusedField == .endpoint) {
                TextField(text: Binding(get: { draft.endpoint }, set: changeEndpoint), prompt: Text(verbatim: "https://api.example.com/v1")) {
                    Text(NSLocalizedString("model.connections.endpoint", comment: "API endpoint"))
                }
                    .keyboardType(.URL).focused($focusedField, equals: .endpoint)
                    .submitLabel(.next).onSubmit { focusedField = .key }
                    .accessibilityIdentifier("model.setup.endpoint")
            }
            field(NSLocalizedString("model.setup.api_key", value: "API key", comment: "API key"), focused: focusedField == .key) {
                HStack(spacing: 8) {
                    if showSecret {
                        TextField(keyHint, text: $draft.secret)
                            .focused($focusedField, equals: .key)
                            .submitLabel(.next).onSubmit { focusedField = .model }
                            .accessibilityIdentifier("model.setup.key")
                    } else {
                        SecureField(keyHint, text: $draft.secret)
                            .focused($focusedField, equals: .key)
                            .submitLabel(.next).onSubmit { focusedField = .model }
                            .accessibilityIdentifier("model.setup.key")
                    }
                    Button {
                        showSecret.toggle()
                    } label: {
                        Image(systemName: showSecret ? "eye.slash" : "eye")
                            .foregroundStyle(.secondary)
                            .frame(minWidth: 32, minHeight: 32)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(NSLocalizedString(
                        showSecret ? "model.setup.hide_key" : "model.setup.show_key",
                        value: showSecret ? "Hide API key" : "Show API key",
                        comment: "Toggle API key visibility"
                    ))
                    .accessibilityIdentifier("model.setup.key.toggle")
                }
            }
            .onChange(of: draft.secret) { _, value in if !value.isEmpty { clearedDraftKey = false } }
            if clearedDraftKey {
                Label("model.setup.key_cleared", systemImage: "key")
                    .font(.subheadline).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
            }
            VStack(alignment: .leading, spacing: 10) {
                Text("model.setup.pick_model")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                Text(needsKey ? LocalizedStringKey("model.setup.key_needed") : LocalizedStringKey("model.setup.discovery_choice"))
                    .font(.subheadline)
                    .foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)

                HStack(spacing: 10) {
                    Button(action: discover) {
                        HStack(spacing: 6) {
                            if discovering {
                                ProgressView().controlSize(.small)
                            } else {
                                Image(systemName: "magnifyingglass")
                            }
                            Text(NSLocalizedString("model.setup.discover", value: "Discover models", comment: "Discover models"))
                                .font(.subheadline.weight(.medium))
                        }
                        .padding(.horizontal, 14)
                        .frame(minHeight: 40)
                    }
                    .buttonStyle(NolaSecondaryButtonStyle())
                    .accessibilityIdentifier("model.setup.discover")
                    .disabled(discovering || needsKey || draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || busy || draft.savedModel != nil)

                    if discovering {
                        Button(NSLocalizedString("model.connections.cancel", comment: "Cancel discovery")) { cancelDiscovery() }
                            .frame(minHeight: 40)
                    }
                }

                if !discoveredModels.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(String.localizedStringWithFormat(String(localized: "model.setup.found_count"), Int64(discoveredModels.count)))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                ForEach(discoveredModels, id: \.id) { item in
                                    let isPicked = draft.modelID.trimmingCharacters(in: .whitespacesAndNewlines) == item.id
                                    Button {
                                        draft.pickModel(item.id)
                                    } label: {
                                        Text(item.displayName)
                                            .font(.footnote.weight(isPicked ? .semibold : .medium))
                                            .foregroundStyle(isPicked ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
                                            .padding(.horizontal, 12)
                                            .frame(minHeight: 34)
                                            .background(
                                                isPicked
                                                    ? (colorScheme == .dark ? Color.white.opacity(0.15) : DesignTokens.surfaceColor)
                                                    : (colorScheme == .dark ? Color.white.opacity(0.05) : DesignTokens.rowFillColor),
                                                in: Capsule()
                                            )
                                            .overlay(
                                                Capsule().strokeBorder(
                                                    isPicked ? DesignTokens.focusBorderColor(for: colorScheme) : DesignTokens.hairlineBorderColor(for: colorScheme),
                                                    lineWidth: isPicked ? 1.2 : 0.75
                                                )
                                            )
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                            .padding(.vertical, 2)
                        }
                        .accessibilityIdentifier("model.setup.discovered")
                    }
                } else if let suggested = selectedPreset?.suggestedModels, !suggested.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(String(localized: "model.setup.suggestions"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                ForEach(suggested, id: \.self) { modelID in
                                    let isPicked = draft.modelID.trimmingCharacters(in: .whitespacesAndNewlines) == modelID
                                    Button {
                                        draft.pickModel(modelID)
                                    } label: {
                                        Text(modelID)
                                            .font(.footnote.weight(isPicked ? .semibold : .medium))
                                            .foregroundStyle(isPicked ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
                                            .padding(.horizontal, 12)
                                            .frame(minHeight: 34)
                                            .background(
                                                isPicked
                                                    ? (colorScheme == .dark ? Color.white.opacity(0.15) : DesignTokens.surfaceColor)
                                                    : (colorScheme == .dark ? Color.white.opacity(0.05) : DesignTokens.rowFillColor),
                                                in: Capsule()
                                            )
                                            .overlay(
                                                Capsule().strokeBorder(
                                                    isPicked ? DesignTokens.focusBorderColor(for: colorScheme) : DesignTokens.hairlineBorderColor(for: colorScheme),
                                                    lineWidth: isPicked ? 1.2 : 0.75
                                                )
                                            )
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }

                field(NSLocalizedString("model.setup.model_id", value: "Default model ID", comment: "Default model ID"), focused: focusedField == .model) {
                    TextField(NSLocalizedString("model.setup.model_hint", value: "Model ID from your service", comment: "Model ID hint"), text: $draft.modelID)
                        .focused($focusedField, equals: .model)
                        .submitLabel(.done).onSubmit { focusedField = nil }
                        .accessibilityIdentifier("model.setup.modelID")
                }
            }
            DisclosureGroup(isExpanded: $showsAdvanced) {
                VStack(alignment: .leading, spacing: 14) {
                    let title = NSLocalizedString("model.connections.protocol", comment: "Protocol")
                    VStack(alignment: .leading, spacing: 6) {
                        Text(title).font(.subheadline.weight(.medium)).foregroundStyle(.primary)
                        NolaMenuField(
                            title: title,
                            selection: Binding(
                                get: { draft.wire },
                                set: { value in
                                    guard value != draft.wire else { return }
                                    clearSuggestedModel()
                                    draft.wire = value
                                }
                            ),
                            choices: [ModelWireProtocol.chatCompletions, .responses, .anthropic, .gemini].map {
                                .init(id: $0.rawValue, title: $0.menuTitle)
                            }
                        )
                        .disabled(busy || draft.savedModel != nil)
                        .accessibilityIdentifier("model.setup.protocol")
                    }
                    Text(NSLocalizedString("model.protocol.guidance", value: "For tools with reasoning, choose Responses if your service supports it. Some Chat Completions models require reasoning to be disabled explicitly.", comment: "API protocol compatibility guidance"))
                        .font(.subheadline).foregroundStyle(.primary)
                }.padding(.top, 8)
            } label: {
                Text(NSLocalizedString("model.setup.advanced", value: "Advanced settings", comment: "Advanced settings"))
                    .frame(minHeight: 44)
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle(toggleIdentifier: "model.setup.advanced"))
            if let error {
                VStack(alignment: .leading, spacing: 8) {
                    Text(error).font(.callout).foregroundStyle(DesignTokens.dangerColor).textSelection(.enabled).accessibilityIdentifier("model.setup.error")
                    if draft.savedModel != nil {
                        Button {
                            draft.savedModel = nil
                            self.error = nil
                        } label: {
                            Text(NSLocalizedString("model.setup.start_over_edit", value: "Start Over / Edit", comment: "Reset locked setup form after save error"))
                                .font(.footnote.weight(.medium))
                                .frame(minHeight: 40)
                        }
                        .buttonStyle(NolaSecondaryButtonStyle())
                        .disabled(busy)
                        .accessibilityIdentifier("model.setup.startOver")
                    }
                }
            }
            Button(action: save) {
                HStack(spacing: 8) {
                    if busy { ProgressView().tint(DesignTokens.choiceSelectedForegroundColor) }
                    Text(NSLocalizedString("model.setup.save", value: "Save and use", comment: "Save and use model"))
                        .font(.subheadline.weight(.semibold))
                }
                .frame(maxWidth: .infinity, minHeight: 46)
            }
            .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 23))
            .disabled(saveDisabled)
            .accessibilityIdentifier("model.setup.save")
        }
        .textInputAutocapitalization(.never).autocorrectionDisabled()
        .onChange(of: discoveryRoute) { _, _ in cancelDiscovery(); discoveredModels = [] }
        .task(id: presetAttempt) {
            guard presets.isEmpty else { return }
            presetLoadFailed = false
            do {
                let received = try await service.providerPresets()
                if !Task.isCancelled { presets = received }
            } catch {
                if !Task.isCancelled { presetLoadFailed = true }
            }
        }
        .onDisappear { cancelDiscovery() }
    }

    private func field<Content: View>(_ title: String, focused: Bool = false, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.subheadline.weight(.medium)).foregroundStyle(.primary)
            content().disabled(busy || draft.savedModel != nil).padding(.horizontal, 12).padding(.vertical, 10).frame(minHeight: 44)
                .background(NolaSurfaceBackground(fill: DesignTokens.surfaceColor,
                    border: focused ? DesignTokens.focusBorderColor(for: colorScheme) : DesignTokens.hairlineBorderColor(for: colorScheme),
                    cornerRadius: 10, raised: false))
        }
    }

    private func cancelDiscovery() {
        discoveryAttempt = nil
        discoveryTask?.cancel(); discoveryTask = nil; discovering = false
    }

    private func discover() {
        focusedField = nil
        guard !discovering, !busy else { return }
        let address = draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URLComponents(string: address), let scheme = url.scheme?.lowercased(),
              ["http", "https"].contains(scheme), url.host != nil, url.user == nil,
              url.password == nil, url.query == nil, url.fragment == nil else {
            error = IOSModelConnectionInputError.invalidEndpoint.localizedDescription
            return
        }
        let route = discoveryRoute, token = UUID()
        error = nil; discovering = true; discoveryAttempt = token
        discoveryTask = Task { @MainActor in
            defer {
                if discoveryAttempt == token { discovering = false; discoveryTask = nil; discoveryAttempt = nil }
            }
            do {
                let result = try await service.discover(endpoint: address, wireProtocol: route[2], secret: route[1], name: route[3])
                guard !Task.isCancelled, discoveryAttempt == token, discoveryRoute == route else { return }
                discoveredModels = result
                if !result.isEmpty { clearedDraftKey = false }
                if result.isEmpty { error = NSLocalizedString("model.setup.discovery_empty", value: "No models were returned. You can enter a model ID manually.", comment: "Empty discovery") }
            } catch {
                guard !Task.isCancelled, discoveryAttempt == token, discoveryRoute == route else { return }
                self.error = error.localizedDescription + " " + NSLocalizedString("model.setup.discovery_manual", value: "You can still enter the model ID manually and save.", comment: "Manual configuration after discovery failure")
            }
        }
    }

    private func save() {
        guard !busy else { return }
        focusedField = nil
        busy = true; error = nil
        let service = self.service
        let savedModel = draft.savedModel
        let name = draft.name
        let endpoint = draft.endpoint
        let wire = draft.wire
        let secret = draft.secret
        let modelID = draft.modelID
        let trimmedModelID = modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        let matchedDiscovered = discoveredModels.first { $0.id == trimmedModelID }
        Task { @MainActor in
            defer { busy = false }
            await Task.yield()
            do {
                // If setting the default was rejected, retry that exact saved model instead
                // of creating a second connection with the same entered credentials.
                let model: ModelInfo
                if let savedModel {
                    model = savedModel
                } else {
                    let configured: ModelInfo = try await Task.detached(priority: .userInitiated) {
                        let connection = try service.create(
                            name: name,
                            endpoint: endpoint,
                            wireProtocol: wire,
                            secret: secret,
                            modelID: modelID,
                            discoveredModel: matchedDiscovered
                        )
                        guard let profile = try service.application.listModelProfiles().first(where: {
                            guard $0.enabled, $0.deletedAtMs == nil,
                                  let source = try? JSONSerialization.jsonObject(with: Data($0.sourceJSON.utf8)) as? [String: Any] else { return false }
                            return source["connectionID"] as? String == connection.id
                                && $0.modelName == trimmedModelID
                                && source["wireProtocol"] as? String == wire
                        }), let resolved = ModelSelectionManager.modelInfo(from: profile) else {
                            throw IOSApplicationRuntimeError.invalidResponse
                        }
                        return resolved
                    }.value
                    model = configured
                    draft.savedModel = configured
                }
                try ModelSelectionManager.commitSelectedModel(model, using: service.application)
                draft.secret = ""
                draft = IOSModelSetupDraft()
                onSaved(model)
            } catch { self.error = error.localizedDescription }
        }
    }
}

struct IOSModelProtocolEditor: View {
    let model: ModelInfo
    let refreshOnOpen: Bool
    let service: IOSModelConnectionService
    let onSaved: (ModelInfo) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var wire: ModelWireProtocol
    @State private var error: String?
    @State private var saving = false
    @State private var refreshing = false
    @State private var options: [AppleModelCatalogDiscovery.Model] = []
    @State private var selectedID = ""

    init(model: ModelInfo, service: IOSModelConnectionService, refreshOnOpen: Bool = false, onSaved: @escaping (ModelInfo) -> Void) {
        self.refreshOnOpen = refreshOnOpen
        self.model = model; self.service = service; self.onSaved = onSaved
        _wire = State(initialValue: model.wireProtocol ?? .chatCompletions)
    }

    @MainActor
    private func refreshCatalog() async {
        guard !refreshing, !saving else { return }
        refreshing = true
        error = nil
        defer { refreshing = false }
        do {
            let fresh = try await service.availableModels(for: model)
            guard !Task.isCancelled else { return }
            options = fresh
            if !fresh.contains(where: { $0.id == selectedID }) { selectedID = "" }
            if fresh.isEmpty { error = NSLocalizedString("model.setup.discovery_empty", comment: "") }
        } catch {
            if !Task.isCancelled { self.error = error.localizedDescription }
        }
    }

    var body: some View {
        Form {
            Group {
            Section {
                Text(model.effectiveUpstreamModelId).textSelection(.enabled)
                Text(model.baseURL ?? "").font(.footnote).foregroundStyle(.secondary).textSelection(.enabled)
                Picker(NSLocalizedString("model.connections.protocol", comment: "Protocol"), selection: $wire) {
                    ForEach([ModelWireProtocol.responses, .chatCompletions, .anthropic, .gemini], id: \.self) { option in
                        Text(verbatim: option.menuTitle).tag(option)
                    }
                }
                .pickerStyle(.menu)
                .accessibilityIdentifier("model.protocol.selection")
            } footer: {
                Text(NSLocalizedString("model.protocol.guidance", value: "For tools with reasoning, choose Responses if your service supports it. Some Chat Completions models require reasoning to be disabled explicitly.", comment: "API protocol compatibility guidance"))
            }
            if wire == model.wireProtocol {
                Section {
                    Button {
                        Task { await refreshCatalog() }
                    } label: {
                        HStack {
                            Label(NSLocalizedString("model.chatgpt.refresh", comment: ""), systemImage: "arrow.clockwise")
                            if refreshing { ProgressView() }
                        }
                    }.disabled(saving || refreshing)
                    if !options.isEmpty {
                        Picker(NSLocalizedString("model.setup.discovered", comment: ""), selection: $selectedID) {
                            Text(model.effectiveUpstreamModelId).tag("")
                            ForEach(options.filter { $0.id != model.effectiveUpstreamModelId }, id: \.id) {
                                Text($0.displayName).tag($0.id)
                            }
                        }.disabled(saving || refreshing)
                    }
                }
            }
            if let error { Text(error).foregroundStyle(DesignTokens.dangerColor).textSelection(.enabled) }
            Button(NSLocalizedString("model.setup.save", value: "Save and use", comment: "Save and use model")) {
                guard !saving else { return }
                saving = true; error = nil
                let service = self.service
                let targetModel = self.model
                let targetWire = self.wire
                let choice = wire == model.wireProtocol ? options.first { $0.id == selectedID } : nil
                Task { @MainActor in
                    defer { saving = false }
                    await Task.yield()
                    do {
                        let configured = try await Task.detached(priority: .userInitiated) {
                            try service.configureProtocol(for: targetModel, wireProtocol: targetWire, choice: choice)
                        }.value
                        try ModelSelectionManager.commitSelectedModel(configured, using: service.application)
                        onSaved(configured)
                        dismiss()
                    } catch { self.error = error.localizedDescription }
                }
            }.disabled(saving || refreshing || (wire == model.wireProtocol && selectedID.isEmpty))
                .frame(minHeight: 44).accessibilityIdentifier("model.protocol.save")
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .task { if refreshOnOpen && options.isEmpty { await refreshCatalog() } }
        .nolaGroupedSurface()
        .navigationTitle(NSLocalizedString("model.connections.protocol", comment: "Protocol"))
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button(L10n.close) { dismiss() } } }
    }
}

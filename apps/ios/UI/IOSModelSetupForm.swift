// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

private let providerAddressExample = "https://api.example.com/v1"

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
    // A collapsed form can be released and rebuilt before the user saves.
    // Keep the exact Core entries with the ID, including their limits and capabilities.
    var discoveredModels: [AppleModelCatalogDiscovery.Model] = []
    var saving = false
    var error: String?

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

/// Choosing a catalog entry only changes the draft. The parent commits it on Save and use.
private struct IOSModelCatalogList: View {
    let models: [AppleModelCatalogDiscovery.Model]
    let selectedID: String
    let choose: (String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var search = ""

    var body: some View {
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = query.isEmpty ? models : models.filter {
            $0.id.localizedCaseInsensitiveContains(query) || $0.displayName.localizedCaseInsensitiveContains(query)
        }
        List(matches, id: \.id) { model in
            let selected = selectedID == model.id
            Button {
                choose(model.id)
                dismiss()
            } label: {
                HStack {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(verbatim: model.displayName).foregroundStyle(DesignTokens.contentColor)
                        if model.displayName != model.id {
                            Text(verbatim: model.id).font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                    Spacer()
                    if selected { Image(systemName: "checkmark").accessibilityHidden(true) }
                }
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .accessibilityAddTraits(selected ? .isSelected : [])
            .accessibilityIdentifier("model.catalog.option.\(model.id)")
        }
        .listStyle(.plain)
        .overlay { if matches.isEmpty { ContentUnavailableView.search(text: query) } }
        .navigationTitle("model.picker.title")
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $search, placement: .navigationBarDrawer(displayMode: .always), prompt: "model.picker.search")
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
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
    private var busy: Bool { draft.saving }
    @State private var choosingModel = false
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
                    if presets.isEmpty {
                        ProgressView().controlSize(.small)
                    } else {
                        Text(selectedPreset?.title ?? String(localized: "model.setup.preset.custom"))
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: 4)
                        Image(systemName: "chevron.up.chevron.down").font(.footnote.weight(.semibold))
                    }
                }
                .foregroundStyle(DesignTokens.contentColor)
                .padding(.horizontal, 14)
                .frame(maxWidth: .infinity, minHeight: 48)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                .contentShape(Rectangle())
            }
            .disabled(presets.isEmpty || busy || draft.savedModel != nil)
            .accessibilityLabel(Text("model.setup.step_provider"))
            .accessibilityValue(Text(selectedPreset?.title ?? String(localized: "model.setup.preset.custom")))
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
        draft.discoveredModels = []
    }

    private func applyPreset(_ preset: AppleModelProviderPreset) {
        draft.error = nil
        let previous = selectedPreset
        // Keep the whole form scrollable while the user reviews a preset.
        focusedField = nil
        if preset.isCustom && previous == nil { return }
        if previous?.id != preset.id {
            let useDefaultName = draft.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || previous?.defaultName == draft.name
            if draft.endpoint == preset.endpoint && draft.wire != preset.wire { clearSuggestedModel() }
            changeEndpoint(preset.endpoint)
            draft.wire = preset.wire
            if useDefaultName { draft.name = preset.defaultName }
        }
    }

    private func stepHeader(_ number: Int, title: String) -> some View {
        HStack(spacing: 8) {
            Text("\(number)")
                .font(.caption.weight(.bold).monospacedDigit())
                .foregroundStyle(DesignTokens.onActionColor)
                .frame(width: 22, height: 22)
                .background(DesignTokens.primaryColor, in: Circle())
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(DesignTokens.contentColor)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            stepHeader(1, title: String(localized: "model.setup.step_provider"))
            providerPicker
            field(NSLocalizedString("model.connections.name", comment: "Connection name"), focused: focusedField == .name) {
                TextField("model.connections.name", text: $draft.name,
                          prompt: .nolaFieldPrompt(String(localized: "model.setup.name_hint")))
                    .focused($focusedField, equals: .name)
                    .submitLabel(.next).onSubmit { focusedField = .endpoint }
                    .accessibilityIdentifier("model.setup.name")
            }

            field(NSLocalizedString("model.connections.endpoint", comment: "API address"), focused: focusedField == .endpoint) {
                TextField("model.connections.endpoint", text: Binding(get: { draft.endpoint }, set: changeEndpoint),
                          prompt: .nolaFieldPrompt(providerAddressExample))
                    .keyboardType(.URL).focused($focusedField, equals: .endpoint)
                    .submitLabel(.next).onSubmit { focusedField = .key }
                    .accessibilityIdentifier("model.setup.endpoint")
            }
            stepHeader(2, title: NSLocalizedString("model.setup.api_key", value: "API key", comment: "API key"))
            field(focused: focusedField == .key) {
                HStack(spacing: 8) {
                    if showSecret {
                        TextField("model.setup.api_key", text: $draft.secret, prompt: .nolaFieldPrompt(keyHint))
                            .focused($focusedField, equals: .key)
                            .submitLabel(.next).onSubmit { focusedField = .model }
                            .accessibilityIdentifier("model.setup.key")
                    } else {
                        SecureField("model.setup.api_key", text: $draft.secret, prompt: .nolaFieldPrompt(keyHint))
                            .focused($focusedField, equals: .key)
                            .submitLabel(.next).onSubmit { focusedField = .model }
                            .accessibilityIdentifier("model.setup.key")
                    }
                    Button {
                        showSecret.toggle()
                    } label: {
                        Image(systemName: showSecret ? "eye.slash" : "eye")
                            .foregroundStyle(.secondary)
                            .frame(minWidth: 44, minHeight: 44)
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
                stepHeader(3, title: String(localized: "model.setup.pick_model"))
                Text(needsKey ? LocalizedStringKey("model.setup.key_needed") : LocalizedStringKey("model.setup.discovery_choice"))
                    .font(.subheadline)
                    .foregroundStyle(DesignTokens.contentColor)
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

                if !draft.discoveredModels.isEmpty {
                    Button {
                        focusedField = nil
                        choosingModel = true
                    } label: {
                        HStack {
                            Text(String.localizedStringWithFormat(String(localized: "model.setup.found_count"), Int64(draft.discoveredModels.count)))
                            Spacer()
                            Image(systemName: "chevron.forward").font(.footnote)
                        }
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .contentShape(Rectangle())
                    }
                    .disabled(discovering || busy || draft.savedModel != nil)
                    .accessibilityIdentifier("model.setup.discovered")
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
                                    .disabled(busy || draft.savedModel != nil)
                                }
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }

                field(NSLocalizedString("model.setup.model_id", value: "Default model ID", comment: "Default model ID"), focused: focusedField == .model) {
                    TextField("model.setup.model_id", text: $draft.modelID,
                              prompt: .nolaFieldPrompt(String(localized: "model.setup.model_hint")))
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
            if let error = draft.error {
                VStack(alignment: .leading, spacing: 8) {
                    Text(error).font(.callout).foregroundStyle(DesignTokens.dangerColor).textSelection(.enabled).accessibilityIdentifier("model.setup.error")
                    if draft.savedModel != nil {
                        Button {
                            draft.savedModel = nil
                            draft.error = nil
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
        .navigationDestination(isPresented: $choosingModel) {
            IOSModelCatalogList(models: draft.discoveredModels, selectedID: draft.modelID.trimmingCharacters(in: .whitespacesAndNewlines)) {
                draft.pickModel($0)
            }
        }
        .onChange(of: discoveryRoute) { _, _ in
            cancelDiscovery()
            choosingModel = false
            draft.discoveredModels = []
        }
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

    private func field<Content: View>(_ title: String? = nil, focused: Bool = false, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if let title { Text(title).font(.subheadline.weight(.medium)).foregroundStyle(.primary) }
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
            draft.error = IOSModelConnectionInputError.invalidEndpoint.localizedDescription
            return
        }
        let route = discoveryRoute, token = UUID()
        draft.error = nil; discovering = true; discoveryAttempt = token
        discoveryTask = Task { @MainActor in
            defer {
                if discoveryAttempt == token { discovering = false; discoveryTask = nil; discoveryAttempt = nil }
            }
            do {
                let result = try await service.discover(endpoint: address, wireProtocol: route[2], secret: route[1], name: route[3])
                guard !Task.isCancelled, discoveryAttempt == token, discoveryRoute == route else { return }
                draft.discoveredModels = result
                if !result.isEmpty {
                    clearedDraftKey = false
                    choosingModel = true
                }
                if result.isEmpty { draft.error = NSLocalizedString("model.setup.discovery_empty", value: "No models were returned. You can enter a model ID manually.", comment: "Empty discovery") }
            } catch {
                guard !Task.isCancelled, discoveryAttempt == token, discoveryRoute == route else { return }
                draft.error = error.localizedDescription + " " + NSLocalizedString("model.setup.discovery_manual", value: "You can still enter the model ID manually and save.", comment: "Manual configuration after discovery failure")
            }
        }
    }

    private func save() {
        guard !saveDisabled else { return }
        cancelDiscovery()
        focusedField = nil
        draft.saving = true; draft.error = nil
        let service = self.service
        let savedModel = draft.savedModel
        let name = draft.name
        let endpoint = draft.endpoint
        let wire = draft.wire
        let secret = draft.secret
        let modelID = draft.modelID
        let trimmedModelID = modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        let matchedDiscovered = draft.discoveredModels.first { $0.id == trimmedModelID }
        Task { @MainActor in
            defer { draft.saving = false }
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
                draft = IOSModelSetupDraft()
                onSaved(model)
            } catch { draft.error = error.localizedDescription }
        }
    }
}

/// Edit the connection itself, not a second catalog entry for the same model.
struct IOSManualProviderEditor: View {
    let provider: IOSManualModelProvider
    let service: IOSModelConnectionService
    let onCommit: (Bool) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var name: String
    @State private var endpoint: String
    @State private var secret = ""
    @State private var clearSecret = false
    @State private var saving = false
    @State private var confirmingDelete = false
    @State private var confirmingDiscard = false
    @State private var error: String?
    @FocusState private var focus: Field?
    private enum Field { case name, endpoint, key }

    init(provider: IOSManualModelProvider, service: IOSModelConnectionService, onCommit: @escaping (Bool) -> Void) {
        self.provider = provider
        self.service = service
        self.onCommit = onCommit
        _name = State(initialValue: provider.connection.display_name)
        _endpoint = State(initialValue: provider.connection.base_url)
    }

    private var address: String { endpoint.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var addressChanged: Bool { address != provider.connection.base_url }
    private var needsReplacement: Bool {
        addressChanged && provider.connection.hasBoundCredential && !clearSecret && secret.isEmpty
    }
    private var modified: Bool {
        name != provider.connection.display_name || addressChanged || clearSecret || !secret.isEmpty
    }

    var body: some View {
        Form {
            Section {
                VStack(alignment: .leading, spacing: 5) {
                    Text("model.connections.name").font(.subheadline.weight(.medium))
                    TextField("model.connections.name", text: $name,
                              prompt: .nolaFieldPrompt(String(localized: "model.connections.name")))
                        .focused($focus, equals: .name)
                        .submitLabel(.next).onSubmit { focus = .endpoint }
                        .accessibilityIdentifier("model.connection.name")
                }
                VStack(alignment: .leading, spacing: 5) {
                    Text("model.connections.endpoint").font(.subheadline.weight(.medium))
                    TextField("model.connections.endpoint", text: $endpoint,
                              prompt: .nolaFieldPrompt(providerAddressExample))
                        .keyboardType(.URL).focused($focus, equals: .endpoint)
                        .submitLabel(.done).onSubmit { focus = nil }
                        .accessibilityIdentifier("model.connection.endpoint")
                        .onChange(of: address) { _, _ in
                            clearSecret = false
                            error = secret.isEmpty ? nil : String(localized: "model.setup.key_cleared")
                            secret = ""
                        }
                }
                Text("model.connections.scope").font(.subheadline)
            }
            Section {
                VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
                    Text("model.setup.api_key").font(.subheadline.weight(.medium))
                    SecureField("model.setup.api_key", text: $secret,
                                prompt: .nolaFieldPrompt(String(localized: "model.setup.key_hint")))
                        .focused($focus, equals: .key).submitLabel(.done).onSubmit { focus = nil }
                        .disabled(clearSecret).privacySensitive()
                        .accessibilityLabel(Text("model.setup.api_key"))
                        .accessibilityIdentifier("model.connection.key")
                }
                if provider.connection.hasBoundCredential {
                    Toggle("model.connections.remove_key", isOn: $clearSecret)
                        .onChange(of: clearSecret) { _, remove in if remove { secret = "" } }
                    if !clearSecret {
                        Text(addressChanged ? LocalizedStringKey("model.setup.replace_secret") : LocalizedStringKey("model.connections.keep_key"))
                            .font(.subheadline)
                    }
                }
            }
            if let error {
                Section {
                    Text(error).foregroundStyle(DesignTokens.dangerColor)
                        .accessibilityIdentifier("model.connection.error")
                }
            }
            Section {
                Button(role: .destructive) {
                    focus = nil
                    confirmingDelete = true
                } label: {
                    Label("model.connections.delete", systemImage: "trash")
                        .foregroundStyle(DesignTokens.dangerColor)
                        .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightCompact, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .accessibilityIdentifier("model.connection.remove")
            }
        }
        .nolaGroupedSurface()
        .listSectionSpacing(DesignTokens.spacing_lg)
        .textInputAutocapitalization(.never).autocorrectionDisabled()
        .scrollDismissesKeyboard(.interactively)
        .disabled(saving)
        .navigationTitle("model.connections.edit")
        .navigationBarTitleDisplayMode(.inline)
        .interactiveDismissDisabled(modified || saving)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button {
                    focus = nil
                    if modified { confirmingDiscard = true } else { dismiss() }
                } label: {
                    Label("common.cancel", systemImage: "xmark").labelStyle(.iconOnly)
                }
                .disabled(saving).accessibilityIdentifier("model.connection.close")
            }
            ToolbarItem(placement: .confirmationAction) {
                Button { commit(deleting: false) } label: {
                    Label("common.save", systemImage: "checkmark").labelStyle(.iconOnly)
                }
                .disabled(saving || !modified || needsReplacement || address.isEmpty ||
                          name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                .accessibilityIdentifier("model.connection.save")
            }
        }
        .alert("model.setup.discard_title", isPresented: $confirmingDiscard) {
            Button("model.setup.discard", role: .destructive) { dismiss() }
            Button("model.setup.keep_editing", role: .cancel) {}
        }
        .alert("model.connections.delete", isPresented: $confirmingDelete) {
            Button("model.connections.delete", role: .destructive) { commit(deleting: true) }
                .accessibilityIdentifier("model.connection.remove.confirm")
            Button("common.cancel", role: .cancel) {}
                .accessibilityIdentifier("model.connection.remove.cancel")
        } message: {
            Text(verbatim: provider.connection.display_name + "\n" + String(localized: "model.connections.delete_hint"))
        }
    }

    private func commit(deleting: Bool) {
        guard !saving else { return }
        saving = true
        focus = nil
        error = nil
        let service = self.service, provider = self.provider, name = self.name, address = self.address
        let key = secret, clear = clearSecret
        Task { @MainActor in
            defer { saving = false }
            do {
                try await Task.detached(priority: .userInitiated) {
                    if deleting { try service.deleteManualProvider(provider) }
                    else {
                        try service.updateManualProvider(provider, name: name, endpoint: address, secret: key, clearSecret: clear)
                    }
                }.value
                secret = ""
                onCommit(deleting)
                dismiss()
            } catch {
                self.error = error.localizedDescription
            }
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
                .disabled(saving || refreshing)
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
                        let current = model.effectiveUpstreamModelId
                        NavigationLink {
                            let entries = options.contains(where: { $0.id == current })
                                ? options : [.init(id: current)] + options
                            IOSModelCatalogList(models: entries, selectedID: selectedID.isEmpty ? current : selectedID) {
                                selectedID = $0 == current ? "" : $0
                            }
                        } label: {
                            LabeledContent("model.setup.discovered", value: selectedID.isEmpty ? current : selectedID)
                        }
                        .disabled(saving || refreshing)
                        .accessibilityIdentifier("model.protocol.discovered")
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
        .interactiveDismissDisabled(saving)
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button(L10n.close) { dismiss() }.disabled(saving) } }
    }
}

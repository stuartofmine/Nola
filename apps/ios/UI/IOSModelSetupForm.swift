// SPDX-License-Identifier: Apache-2.0
import SwiftUI

/// The model center keeps this draft alive when its pager releases an offscreen form.
struct IOSModelSetupDraft {
    var endpoint = ""
    var secret = ""
    var modelID = ""
    var name = ""
    var wire = "chat_completions"
    var savedModel: ModelInfo?

    var hasChanges: Bool {
        !endpoint.isEmpty || !secret.isEmpty || !modelID.isEmpty || !name.isEmpty
            || wire != "chat_completions" || savedModel != nil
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

    private var saveDisabled: Bool {
        busy || draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || draft.modelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private struct ProviderPreset: Identifiable {
        let id: String
        let title: String
        let endpoint: String
        let wire: String
        let defaultName: String
        let suggestedModels: [String]
    }

    private var presets: [ProviderPreset] {
        [
            .init(id: "openai", title: "OpenAI", endpoint: "https://api.openai.com/v1", wire: "responses", defaultName: "OpenAI", suggestedModels: ["gpt-5.4", "gpt-5.4-mini", "o3"]),
            .init(id: "anthropic", title: "Anthropic", endpoint: "https://api.anthropic.com/v1", wire: "anthropic", defaultName: "Anthropic", suggestedModels: ["claude-sonnet-4-5", "claude-opus-4-1", "claude-haiku-3-5"]),
            .init(id: "gemini", title: "Google Gemini", endpoint: "https://generativelanguage.googleapis.com/v1beta", wire: "gemini", defaultName: "Google Gemini", suggestedModels: ["gemini-2.5-pro", "gemini-2.5-flash"]),
            .init(id: "deepseek", title: "DeepSeek", endpoint: "https://api.deepseek.com/v1", wire: "chat_completions", defaultName: "DeepSeek", suggestedModels: ["deepseek-chat", "deepseek-reasoner"]),
            .init(id: "openrouter", title: "OpenRouter", endpoint: "https://openrouter.ai/api/v1", wire: "chat_completions", defaultName: "OpenRouter", suggestedModels: ["openai/gpt-5.4", "anthropic/claude-sonnet-4.5"]),
            .init(id: "ollama", title: "Ollama", endpoint: "http://127.0.0.1:11434/v1", wire: "chat_completions", defaultName: "Ollama", suggestedModels: ["llama3.2", "qwen2.5-coder:14b"]),
            .init(id: "custom", title: NSLocalizedString("model.setup.preset.custom", value: "Custom", comment: "Custom provider preset"), endpoint: "", wire: "chat_completions", defaultName: "", suggestedModels: [])
        ]
    }

    private var selectedPreset: ProviderPreset? {
        presets.first(where: { isPresetSelected($0) })
    }

    @ViewBuilder
    private func stepPill(number: Int, title: String, active: Bool) -> some View {
        HStack(spacing: 5) {
            Text("\(number)")
                .font(.caption2.weight(.bold).monospacedDigit())
                .foregroundStyle(active ? (colorScheme == .dark ? Color.black : Color.white) : .secondary)
                .frame(width: 18, height: 18)
                .background(active ? DesignTokens.contentColor : Color.secondary.opacity(0.22), in: Circle())
            Text(title)
                .font(.caption.weight(active ? .semibold : .regular))
                .foregroundStyle(active ? .primary : .secondary)
                .lineLimit(1)
        }
    }

    private func isPresetSelected(_ preset: ProviderPreset) -> Bool {
        let trimmed = draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        if preset.id == "custom" {
            return !trimmed.isEmpty && !presets.dropLast().contains(where: { $0.endpoint.caseInsensitiveCompare(trimmed) == .orderedSame })
        }
        return preset.endpoint.caseInsensitiveCompare(trimmed) == .orderedSame
    }

    private func changeEndpoint(_ value: String) {
        guard value != draft.endpoint else { return }
        cancelDiscovery()
        discoveredModels = []
        if draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines) != value.trimmingCharacters(in: .whitespacesAndNewlines),
           !draft.secret.isEmpty {
            draft.secret = ""
            clearedDraftKey = true
        }
        showSecret = false
        draft.endpoint = value
    }

    private func applyPreset(_ preset: ProviderPreset) {
        error = nil
        if preset.id == "custom" {
            if presets.dropLast().contains(where: { $0.endpoint.caseInsensitiveCompare(draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines)) == .orderedSame }) {
                changeEndpoint("")
                draft.name = ""
            }
            draft.wire = preset.wire
            focusedField = .endpoint
        } else {
            changeEndpoint(preset.endpoint)
            draft.wire = preset.wire
            if draft.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                || presets.dropLast().contains(where: { $0.defaultName == draft.name }) {
                draft.name = preset.defaultName
            }
            focusedField = preset.id == "ollama" ? .model : .key
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            // 3-step visual progress bar
            HStack(spacing: 6) {
                let hasEndpoint = !draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                let hasModel = !draft.modelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                stepPill(number: 1, title: String(localized: "model.setup.step_provider"), active: true)
                Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                stepPill(number: 2, title: String(localized: "model.setup.step_credentials"), active: hasEndpoint)
                Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                stepPill(number: 3, title: String(localized: "model.setup.step_model"), active: hasModel)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(colorScheme == .dark ? Color.white.opacity(0.05) : DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 12, style: .continuous))

            VStack(alignment: .leading, spacing: 8) {
                Text("1. " + NSLocalizedString("model.setup.presets", value: "Provider presets", comment: "Provider presets heading"))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(presets) { preset in
                            let selected = isPresetSelected(preset)
                            Button {
                                applyPreset(preset)
                            } label: {
                                Text(preset.title)
                                    .font(.footnote.weight(selected ? .semibold : .medium))
                                    .foregroundStyle(selected ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
                                    .padding(.horizontal, 14)
                                    .frame(minHeight: 36)
                                    .background(
                                        selected
                                            ? (colorScheme == .dark ? Color.white.opacity(0.13) : DesignTokens.surfaceColor)
                                            : (colorScheme == .dark ? Color.white.opacity(0.045) : DesignTokens.rowFillColor),
                                        in: Capsule()
                                    )
                                    .overlay(
                                        Capsule().strokeBorder(
                                            selected ? DesignTokens.focusBorderColor(for: colorScheme) : DesignTokens.hairlineBorderColor(for: colorScheme),
                                            lineWidth: selected ? 1 : 0.75
                                        )
                                    )
                                    .frame(minHeight: 44)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .disabled(busy || draft.savedModel != nil)
                            .accessibilityIdentifier("model.setup.preset.\(preset.id)")
                            .accessibilityAddTraits(selected ? .isSelected : [])
                        }
                    }
                    .padding(.vertical, 2)
                }
            }

            Text("2. " + String(localized: "model.setup.endpoint_title"))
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
                        TextField(NSLocalizedString("model.setup.key_hint", value: "As required by your service", comment: "API key hint"), text: $draft.secret)
                            .focused($focusedField, equals: .key)
                            .submitLabel(.next).onSubmit { focusedField = .model }
                            .accessibilityIdentifier("model.setup.key")
                    } else {
                        SecureField(NSLocalizedString("model.setup.key_hint", value: "As required by your service", comment: "API key hint"), text: $draft.secret)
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
                    .font(.footnote).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            VStack(alignment: .leading, spacing: 10) {
                Text("3. " + String(localized: "model.setup.pick_model"))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                Text("model.setup.discovery_choice")
                    .font(.caption)
                    .foregroundStyle(.secondary)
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
                    .disabled(discovering || draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || busy || draft.savedModel != nil)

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
                                        draft.modelID = item.id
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
                                        draft.modelID = modelID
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
                    field(NSLocalizedString("model.connections.protocol", comment: "Protocol")) {
                        Picker(NSLocalizedString("model.connections.protocol", comment: "Protocol"), selection: $draft.wire) {
                            Text(verbatim: "Chat Completions").tag("chat_completions")
                            Text(verbatim: "Responses").tag("responses")
                            Text(verbatim: "Anthropic Messages").tag("anthropic")
                            Text(verbatim: "Google Gemini").tag("gemini")
                        }
                        .pickerStyle(.menu)
                        .labelsHidden()
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .accessibilityIdentifier("model.setup.protocol")
                    }
                    Text(NSLocalizedString("model.protocol.guidance", value: "For tools with reasoning, choose Responses if your service supports it. Some Chat Completions models require reasoning to be disabled explicitly.", comment: "API protocol compatibility guidance"))
                        .font(.footnote).foregroundStyle(.secondary)
                }.padding(.top, 8)
            } label: {
                Text(NSLocalizedString("model.setup.advanced", value: "Advanced settings", comment: "Advanced settings"))
                    .frame(minHeight: 44)
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle())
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
                    Text(verbatim: "Responses").tag(ModelWireProtocol.responses)
                    Text(verbatim: "Chat Completions").tag(ModelWireProtocol.chatCompletions)
                    Text(verbatim: "Anthropic Messages").tag(ModelWireProtocol.anthropic)
                    Text(verbatim: "Google Gemini").tag(ModelWireProtocol.gemini)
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

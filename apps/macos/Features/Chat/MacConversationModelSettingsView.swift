// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

nonisolated enum MacConversationReasoningAdmission {
    @discardableResult
    static func validate(
        declaration: MacReasoningConfiguration?, protocol wireProtocol: MacModelWireProtocol,
        outputLimit: Int, supportsReasoning: Bool, preference: String,
        port: MacApplicationPort = .shared
    ) throws -> MacCanonicalJSONValue {
        let selection: MacCanonicalJSONValue
        if preference == "automatic" { selection = .null }
        else if let declared = declaration?.selection(preference) {
            selection = try MacCanonicalJSONValue(foundationValue: declared)
        } else { throw MacApplicationPortError.rejected("The reasoning preference has no declared transport selection.") }
        return try port.resolveReasoning(declaration: declaration, wireProtocol: wireProtocol,
            outputLimit: outputLimit, supportsReasoning: supportsReasoning,
            requested: selection, tier: nil)
    }
}

struct MacConversationModelSettingsView: View {
    @Bindable var model: MacWorkspaceModel
    @State private var draft: MacConversationModelOverride
    @State private var validationError: String?
    @State private var reasoningValidationError: String?
    @State private var reasoningValidationGeneration = 0
    @State private var isSaving = false
    @State private var responseStyle: String?
    @StateObject private var answering = AppleAnsweringPresentation(MacApplicationPort.shared)
    private let initialResponseStyle: String?
    @Environment(\.locale) private var locale
    @Environment(\.openWindow) private var openWindow
    @State private var numericText: [String: String] = [:]
    @State private var invalidNumericFields: Set<String> = []
    @State private var showsDiscardConfirmation = false
    private let initialDraft: MacConversationModelOverride
    @Environment(\.dismiss) private var dismiss

    init(model: MacWorkspaceModel) {
        self.model = model
        initialDraft = model.conversationModelOverride
        initialResponseStyle = model.responseStyle
        _responseStyle = State(initialValue: model.responseStyle)
        _draft = State(initialValue: model.conversationModelOverride)
    }

    private var inheritedParameters: ModelParameters {
        var parameters = model.defaultModelParameters
        if let context = model.selectedConversation?.contextLimitOverride {
            parameters.maxContextLength = context
        }
        return parameters
    }

    private var draftProtocol: MacModelWireProtocol {
        draft.wireProtocol ?? model.selectedRemoteConfiguration?.wireProtocol ?? .chatCompletions
    }

    private var draftReasoning: MacReasoningConfiguration {
        var value = model.selectedRemoteConfiguration?.reasoning ?? .init()
        value.responses = draftProtocol.usesResponsesTransport
        value.outputLimit = draft.maxOutputTokens ?? inheritedParameters.maxOutputTokens
        return value
    }

    private var reasoningPreferenceOptions: [(String?, String)] {
        var options: [(String?, String)] = [
            (nil, String(localized: "Use model defaults")),
            ("automatic", String(localized: "Automatic"))
        ]
        for value in draftReasoning.options {
            let label: String
            if Int(value) != nil {
                label = value + " " + String(localized: "Tokens")
            } else {
                label = NSLocalizedString(
                    "reasoning.effort." + value,
                    tableName: "Reasoning",
                    value: value,
                    comment: "Thinking effort"
                )
            }
            options.append((value, label))
        }
        return options
    }

    private func normalizeReasoningPreferenceForCurrentConfiguration() {
        guard model.executionHost != .remote else { return }
        let options = draftReasoning.options
        let inherited = inheritedParameters.reasoningPreference ?? "automatic"
        let inheritedIsValid = inherited == "automatic" || options.contains(inherited)
        if let current = draft.reasoningPreference {
            if current != "automatic", !options.contains(current) {
                draft.reasoningPreference = inheritedIsValid ? nil : "automatic"
            }
        } else if !inheritedIsValid {
            draft.reasoningPreference = "automatic"
        }
    }

    private nonisolated struct ReasoningValidationInput: Equatable, Sendable {
        let isRemoteHost: Bool
        let declaration: MacReasoningConfiguration
        let wireProtocol: MacModelWireProtocol
        let outputLimit: Int
        let supportsReasoning: Bool
        let preference: String
    }

    private var responseStyleOptions: [(String?, String)] {
        let styles = answering.answering?.styles ?? []
        let forAll = styles.first { $0.id == answering.answering?.style }.map { " · " + $0.name } ?? ""
        return [(nil, AppleAnsweringText(locale)("sameAsAll") + forAll)] + styles.map { ($0.id, $0.name) }
    }

    private var wireProtocolOptions: [(MacModelWireProtocol?, String)] {
        var result: [(MacModelWireProtocol?, String)] = [(nil, String(localized: "Use model defaults"))]
        for proto in MacModelWireProtocol.allCases {
            result.append((proto, proto.title))
        }
        return result
    }

    private var reasoningValidationInput: ReasoningValidationInput {
        ReasoningValidationInput(
            isRemoteHost: model.executionHost == .remote,
            declaration: draftReasoning,
            wireProtocol: draftProtocol,
            outputLimit: draft.maxOutputTokens ?? inheritedParameters.maxOutputTokens,
            supportsReasoning: model.selectedRemoteConfiguration?.executionCapabilities.reasoning ?? false,
            preference: draft.reasoningPreference ?? inheritedParameters.reasoningPreference ?? "automatic"
        )
    }

    private func evaluateReasoningValidationError(_ input: ReasoningValidationInput) async -> String? {
        guard !input.isRemoteHost else { return nil }
        return await Task.detached(priority: .userInitiated) {
            do {
                try MacConversationReasoningAdmission.validate(
                    declaration: input.declaration,
                    protocol: input.wireProtocol,
                    outputLimit: input.outputLimit,
                    supportsReasoning: input.supportsReasoning,
                    preference: input.preference
                )
                return nil
            } catch {
                return error.localizedDescription
            }
        }.value
    }

    private func saveSettings() {
        guard !isSaving, invalidNumericFields.isEmpty, let owner = model.selectedConversationID else { return }
        let key = model.conversationModelKey
        let resolved = draft.applying(to: inheritedParameters)
        let isLocalModel = model.selectedModelOption?.isLocal == true
        let contextRange = isLocalModel
            ? ModelParameterLimits.localContextTokens
            : ModelParameterLimits.remoteContextTokens
        let seedText = resolved.seed.map(String.init) ?? ""
        if let error = MacModelParameterValidation.message(
            parameters: resolved,
            seedText: seedText,
            isLocal: isLocalModel,
            contextRange: contextRange
        ) {
            validationError = error
            return
        }
        let validationInput = reasoningValidationInput
        isSaving = true
        Task { @MainActor in
            defer { isSaving = false }
            let error = await evaluateReasoningValidationError(validationInput)
            guard model.isModelSettingsPresented, model.selectedConversationID == owner,
                  model.conversationModelKey == key, reasoningValidationInput == validationInput else { return }
            if let error {
                reasoningValidationError = error
                validationError = error
                return
            }
            if model.executionHost == .remote { draft.wireProtocol = nil }
            model.conversationModelOverride = draft
            if responseStyle != initialResponseStyle { model.responseStyle = responseStyle }
            dismiss()
        }
    }

    private func refreshReasoningValidation(_ input: ReasoningValidationInput) async {
        reasoningValidationGeneration &+= 1
        let generation = reasoningValidationGeneration
        let error = await evaluateReasoningValidationError(input)
        guard !Task.isCancelled, reasoningValidationGeneration == generation else { return }
        reasoningValidationError = error
    }

    private var samplingAvailable: Bool {
        model.selectedRemoteConfiguration?.executionCapabilities.samplingParameters ?? true
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(String(localized: "Conversation model settings")).font(.title2.weight(.semibold))
            Text(model.activeModelName).foregroundStyle(.secondary)
            Text(String(localized: "Changes apply only to this conversation and model. Unset values inherit model defaults."))
                .font(.callout).foregroundStyle(.secondary)
            ScrollView {
              VStack(alignment: .leading, spacing: 12) {
                MacSelectionDropdownBar(title: AppleAnsweringText(locale)("style"), identifier: "chat-settings-style", selection: $responseStyle, options: responseStyleOptions)
                if model.executionHost != .remote {
                    MacSelectionDropdownBar(
                        title: String(localized: "API protocol"),
                        selection: $draft.wireProtocol,
                        options: wireProtocolOptions
                    )
                    if !draftReasoning.options.isEmpty || draft.reasoningPreference != nil || reasoningValidationError != nil {
                        MacSelectionDropdownBar(
                            title: String(localized: "Reasoning"),
                            selection: $draft.reasoningPreference,
                            options: reasoningPreferenceOptions
                        )
                    }
                }
                Group {
                    parameter("Temperature", value: $draft.temperature, fallback: inheritedParameters.temperature, range: 0...2)
                    parameter("Top P", value: $draft.topP, fallback: inheritedParameters.topP, range: 0...1)
                }.disabled(!samplingAvailable)
                if !samplingAvailable {
                    Text(String(localized: "Sampling controls are unavailable for this model.", table: "ModelCenter"))
                        .font(.caption).foregroundStyle(.secondary)
                } else if model.selectedRemoteConfiguration?.executionCapabilities.samplingRequiresNoReasoning == true {
                    Text(String(localized: "Sampling only with reasoning off", table: "ModelCenter"))
                        .font(.caption).foregroundStyle(.secondary)
                }
                integerParameter("Output token limit", value: $draft.maxOutputTokens, fallback: inheritedParameters.maxOutputTokens, range: ModelParameterLimits.outputTokens)
                Group {
                    parameter("Presence penalty", value: $draft.presencePenalty, fallback: inheritedParameters.presencePenalty, range: -2...2)
                    parameter("Frequency penalty", value: $draft.frequencyPenalty, fallback: inheritedParameters.frequencyPenalty, range: -2...2)
                }.disabled(!samplingAvailable)
                if model.selectedModelOption?.isLocal == true {
                    integerParameter("Top K", value: $draft.topK, fallback: LocalSamplingSettings(parameters: inheritedParameters).topK, range: 1...1_000_000)
                    parameter("Repetition penalty", value: $draft.repetitionPenalty, fallback: LocalSamplingSettings(parameters: inheritedParameters).repetitionPenalty, range: 0.8...1.4)
                }
                MacSelectionDropdownBar(
                    title: String(localized: "Seed"),
                    selection: Binding(get: {
                        switch draft.seed {
                        case .none: return 0
                        case .clear: return 1
                        case .value: return 2
                        }
                    }, set: { selection in
                        draft.seed = selection == 0 ? nil : selection == 1 ? .clear
                            : .value(Int64(inheritedParameters.seed ?? 0))
                        numericText.removeValue(forKey: "Seed")
                        invalidNumericFields.remove("Seed")
                    }),
                    options: [
                        (0, String(localized: "Use model defaults")),
                        (1, String(localized: "Disabled")),
                        (2, String(localized: "Custom"))
                    ]
                )
                if case .value(let seed) = draft.seed {
                    TextField("Seed", text: Binding(get: {
                        numericText["Seed"] ?? String(seed)
                    }, set: { text in
                        numericText["Seed"] = text
                        if let value = MacSeedOverride.canonicalValue(text) {
                            draft.seed = .value(value)
                            invalidNumericFields.remove("Seed")
                        } else {
                            invalidNumericFields.insert("Seed")
                        }
                    }))
                    .foregroundStyle(invalidNumericFields.contains("Seed") ? MacDesignColor.danger : Color.primary)
                    if invalidNumericFields.contains("Seed") {
                        Label(String(localized: "Enter a valid whole number."), systemImage: "exclamationmark.circle")
                            .font(.caption).foregroundStyle(MacDesignColor.danger)
                    }
                }
                Toggle(String(localized: "Override stop sequences"), isOn: Binding(get: { draft.stopSequences != nil }, set: { draft.stopSequences = $0 ? inheritedParameters.stopSequences : nil }))
                    .toggleStyle(.macSwitch)
                if draft.stopSequences != nil {
                    TextField(String(localized: "Stop sequences, one per line"), text: Binding(get: { draft.stopSequences ?? "" }, set: { draft.stopSequences = $0 }), axis: .vertical)
                }
                if let error = reasoningValidationError {
                    Text(error)
                        .font(.caption).foregroundStyle(MacDesignColor.danger)
                }
              }
              .padding(.horizontal, 4)
            }.frame(minHeight: 300, idealHeight: 390, maxHeight: 500)
            if let validationError { Text(validationError).foregroundStyle(MacDesignColor.danger).font(.caption) }
            HStack {
                Button(String(localized: "Use model defaults")) {
                    draft = .init()
                    numericText = [:]
                    invalidNumericFields = []
                    validationError = nil
                }
                .buttonStyle(MacActionButtonStyle())
                Spacer()
                Button(String(localized: "Cancel")) {
                    if hasUnsavedChanges { showsDiscardConfirmation = true }
                    else { dismiss() }
                }
                .buttonStyle(MacActionButtonStyle())
                .keyboardShortcut(.cancelAction)
                Button(String(localized: "Save"), action: saveSettings)
                    .buttonStyle(.nolaProminent)
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(!invalidNumericFields.isEmpty || isSaving)
            }
        }.padding(24).frame(width: 540)
            .presentationSizing(.fitted)
            .disabled(isSaving)
            .background(MacDesignColor.canvas)
            .task { answering.load() }
            .task(id: reasoningValidationInput) {
                await refreshReasoningValidation(reasoningValidationInput)
            }
            .onChange(of: draft.wireProtocol) { _, _ in
                normalizeReasoningPreferenceForCurrentConfiguration()
            }
            .onChange(of: draft.maxOutputTokens) { _, _ in
                normalizeReasoningPreferenceForCurrentConfiguration()
            }
            .interactiveDismissDisabled(hasUnsavedChanges)
            .confirmationDialog(String(localized: "Discard unsaved changes?"), isPresented: $showsDiscardConfirmation, titleVisibility: .visible) {
                Button(String(localized: "Discard Changes"), role: .destructive) { dismiss() }
                Button(String(localized: "Continue Editing"), role: .cancel) {}
            }
    }

    private var hasUnsavedChanges: Bool {
        draft != initialDraft || responseStyle != initialResponseStyle || !invalidNumericFields.isEmpty
    }

    private func parameter(_ title: String, value: Binding<Double?>, fallback: Double, range: ClosedRange<Double>) -> some View {
        VStack(alignment: .leading, spacing: 4) {
          HStack {
            Toggle(isOn: Binding(get: { value.wrappedValue != nil }, set: {
                value.wrappedValue = $0 ? fallback : nil
                numericText.removeValue(forKey: title)
                invalidNumericFields.remove(title)
            })) { Text(LocalizedStringKey(title)) }
            .toggleStyle(.macSwitch)
            Spacer(minLength: 8)
            TextField(LocalizedStringKey(title), text: Binding(get: {
                numericText[title] ?? (model.executionHost == .remote && value.wrappedValue == nil
                    ? String(localized: "Use model defaults") : String(value.wrappedValue ?? fallback))
            }, set: { text in
                numericText[title] = text
                if let parsed = ModelParameterNumberParser.decimal(text), range.contains(parsed) {
                    value.wrappedValue = parsed
                    invalidNumericFields.remove(title)
                } else {
                    invalidNumericFields.insert(title)
                }
            }))
                .labelsHidden()
                .foregroundStyle(invalidNumericFields.contains(title) ? MacDesignColor.danger : Color.primary)
                .frame(width: 110).disabled(value.wrappedValue == nil)
                .help("\(range.lowerBound)–\(range.upperBound)")
          }
          if invalidNumericFields.contains(title) {
              Label(String(format: String(localized: "Enter a number between %@ and %@."), range.lowerBound.formatted(), range.upperBound.formatted()), systemImage: "exclamationmark.circle")
                  .font(.caption).foregroundStyle(MacDesignColor.danger)
          }
        }
    }
    private func integerParameter(_ title: String, value: Binding<Int?>, fallback: Int, range: ClosedRange<Int>) -> some View {
        VStack(alignment: .leading, spacing: 4) {
          HStack {
            Toggle(isOn: Binding(get: { value.wrappedValue != nil }, set: {
                value.wrappedValue = $0 ? fallback : nil
                numericText.removeValue(forKey: title)
                invalidNumericFields.remove(title)
            })) { Text(LocalizedStringKey(title)) }
            .toggleStyle(.macSwitch)
            Spacer(minLength: 8)
            TextField(LocalizedStringKey(title), text: Binding(get: {
                numericText[title] ?? (model.executionHost == .remote && value.wrappedValue == nil
                    ? String(localized: "Use model defaults") : String(value.wrappedValue ?? fallback))
            }, set: { text in
                numericText[title] = text
                if let parsed = ModelParameterNumberParser.integer(text), range.contains(parsed) {
                    value.wrappedValue = parsed
                    invalidNumericFields.remove(title)
                } else {
                    invalidNumericFields.insert(title)
                }
            }))
                .labelsHidden()
                .foregroundStyle(invalidNumericFields.contains(title) ? MacDesignColor.danger : Color.primary)
                .frame(width: 110).disabled(value.wrappedValue == nil)
                .help("\(range.lowerBound)–\(range.upperBound)")
          }
          if invalidNumericFields.contains(title) {
              Label(String(format: String(localized: "Enter a whole number between %@ and %@."), range.lowerBound.formatted(), range.upperBound.formatted()), systemImage: "exclamationmark.circle")
                  .font(.caption).foregroundStyle(MacDesignColor.danger)
          }
        }
    }
}



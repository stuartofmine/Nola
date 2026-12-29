// SPDX-License-Identifier: AGPL-3.0-only
// Unified cross-platform per-model inference parameters editor.

import SwiftUI

#if os(macOS)
typealias MacModelParameterDraft = AppleModelParameterDraft
typealias MacModelParameterPreset = AppleModelParameterPreset
typealias MacModelParametersRoute = AppleModelParametersRoute
typealias MacModelParameterValidation = AppleModelParameterValidation
typealias MacModelParametersView = AppleModelParametersView
#elseif os(iOS)
typealias ModelParametersView = AppleModelParametersView
#endif

struct AppleModelParameterDraft {
    var parameters: ModelParameters; var text: [String: String] = [:]; var invalidFields: Set<String> = []
    private let baseline: ModelParameters
    var isEdited: Bool { parameters != baseline || !invalidFields.isEmpty }
    init(parameters: ModelParameters) { self.parameters = parameters; self.baseline = parameters }
    mutating func update(_ input: String, field: String, integer keyPath: WritableKeyPath<ModelParameters, Int>, range: ClosedRange<Int>) {
        text[field] = input; guard let v = ModelParameterNumberParser.integer(input), range.contains(v) else { invalidFields.insert(field); return }
        parameters[keyPath: keyPath] = v; invalidFields.remove(field)
    }
    mutating func update(_ input: String, field: String, decimal keyPath: WritableKeyPath<ModelParameters, Double>, range: ClosedRange<Double>) {
        text[field] = input; guard let v = ModelParameterNumberParser.decimal(input), range.contains(v) else { invalidFields.insert(field); return }
        parameters[keyPath: keyPath] = v; invalidFields.remove(field)
    }
}

nonisolated struct ModelParameterDraftFingerprint: Equatable {
    private let values: [String]; private let displayedNumbers: [String: String]
    init(values: [String], numericInput: [String: String], displayedNumbers: [String: String]) {
        self.values = values; self.displayedNumbers = displayedNumbers.merging(numericInput) { _, draft in draft }
    }
}

nonisolated enum AppleModelParameterPreset: String, CaseIterable, Identifiable, Sendable {
    case precise, balanced, creative, custom
    var id: String { rawValue }
    var title: String {
        switch self {
        case .precise: return String(localized: "Precise", table: "ModelCenter")
        case .balanced: return String(localized: "Balanced preset", table: "ModelCenter")
        case .creative: return String(localized: "Creative", table: "ModelCenter")
        case .custom: return String(localized: "Custom", table: "ModelCenter")
        }
    }
    var detail: String {
        switch self {
        case .precise: return String(localized: "Stable answers with less variation.", table: "ModelCenter")
        case .balanced: return String(localized: "A practical default for most conversations.", table: "ModelCenter")
        case .creative: return String(localized: "More variety for drafting and exploration.", table: "ModelCenter")
        case .custom: return String(localized: "Keep the values configured below.", table: "ModelCenter")
        }
    }
    func apply(to p: inout ModelParameters) {
        switch self {
        case .precise: p.temperature = 0.2; p.topP = 0.8
        case .balanced: p.temperature = 0.7; p.topP = 0.9
        case .creative: p.temperature = 1.0; p.topP = 0.95
        case .custom: break
        }
    }
    static func matching(_ p: ModelParameters) -> Self {
        let presets: [(Self, Double, Double)] = [(.precise, 0.2, 0.8), (.balanced, 0.7, 0.9), (.creative, 1.0, 0.95)]
        return presets.first { abs(p.temperature - $0.1) < 0.001 && abs(p.topP - $0.2) < 0.001 }?.0 ?? .custom
    }
}

nonisolated struct AppleModelParametersRoute: Codable, Hashable {
    let modelName: String; let isLocal: Bool; let displayName: String?
    init(modelName: String, isLocal: Bool, displayName: String? = nil) { self.modelName = modelName; self.isLocal = isLocal; self.displayName = displayName }
    var displayTitle: String { let l = displayName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""; return l.isEmpty ? modelName : l }
    static func == (lhs: Self, rhs: Self) -> Bool { lhs.modelName == rhs.modelName && lhs.isLocal == rhs.isLocal }
    func hash(into hasher: inout Hasher) { hasher.combine(modelName); hasher.combine(isLocal) }
}

enum AppleModelParameterValidation {
    static func message(parameters: ModelParameters, seedText: String, isLocal: Bool, contextRange: ClosedRange<Int>) -> String? {
        let rangeFmt = String(localized: "%@ must be between %@ and %@.", table: "ModelCenter")
        if !contextRange.contains(parameters.maxContextLength) { return String(format: rangeFmt, String(localized: "model.parameters.context"), contextRange.lowerBound.formatted(.number), contextRange.upperBound.formatted(.number)) }
        if !ModelParameterLimits.outputTokens.contains(parameters.maxOutputTokens) { return String(format: rangeFmt, String(localized: "model.parameters.max_output"), 64.formatted(.number), ModelParameterLimits.outputTokens.upperBound.formatted(.number)) }
        if let topK = parameters.topK, topK < 1 { return String(format: String(localized: "%@ must be at least %@.", table: "ModelCenter"), String(localized: "model.parameters.top_k"), 1.formatted(.number)) }
        for (field, value, range) in [
            (String(localized: "model.parameters.temperature"), parameters.temperature, 0.0...2.0),
            (String(localized: "model.parameters.top_p"), parameters.topP, 0.0...1.0),
            (String(localized: "model.parameters.presence_penalty"), parameters.presencePenalty, -2.0...2.0),
            (String(localized: "model.parameters.frequency_penalty"), parameters.frequencyPenalty, -2.0...2.0),
        ] where !range.contains(value) { return String(format: rangeFmt, field, range.lowerBound.formatted(.number), range.upperBound.formatted(.number)) }
        if let penalty = parameters.repetitionPenalty, !(0.8...1.4).contains(penalty) { return String(format: rangeFmt, String(localized: "model.parameters.repetition_penalty"), (0.8).formatted(.number), (1.4).formatted(.number)) }
        let seed = seedText.trimmingCharacters(in: .whitespacesAndNewlines)
        if !seed.isEmpty, Int(seed) == nil { return String(localized: "Seed must be a whole number.", table: "ModelCenter") }
        return nil
    }
}

struct AppleModelParametersView: View {
    private enum FieldKey: String, Hashable { case context, compactThreshold, output, temperature, topP, topK, remoteTopK, presence, frequency, repetition, systemPrompt, seed, stopSequences }

    #if os(macOS)
    private nonisolated enum LoadedSnapshot: Sendable {
        case local(MacLocalModelConfigurationStore.ParameterSnapshot)
        case remote(ModelParametersStore.ParameterSnapshot)
    }
    #endif

    let route: AppleModelParametersRoute
    @Environment(\.dismiss) private var dismiss
    #if os(iOS)
    @EnvironmentObject private var container: ServiceContainer; @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @State private var editingSnapshot: ModelParametersStore.ParameterSnapshot?; @State private var reasoningPreference: String
    @State private var reasoningEfforts: [String] = []; @State private var initialSignature: ModelParameterDraftFingerprint?
    @State private var pendingModelRefresh = false
    @State private var hasSaveConflict = false
    @State private var actionBarHeight: CGFloat = 0
    #else
    @State private var saved = false; @State private var isLoading = true; @State private var isSaving = false
    @State private var feedbackID = UUID(); @State private var allowsDiscardClose = false
    @State private var localRevision: UInt64?; @State private var remoteSnapshot: ModelParametersStore.ParameterSnapshot?; @State private var selectedPreset: AppleModelParameterPreset
    #endif
    @State private var loadGeneration = 0
    @State private var parameters: ModelParameters; @State private var seedText: String
    @State private var savedParameters: ModelParameters; @State private var savedSeedText: String
    @State private var numericText: [FieldKey: String] = [:]; @State private var invalidNumericFields: Set<FieldKey> = []
    @State private var showAdvanced = false; @State private var showsDiscardConfirmation = false
    @State private var reloadAfterDiscard = false; @State private var saveError: String?
    @FocusState private var focusedField: FieldKey?

    init(route: AppleModelParametersRoute) {
        self.route = route; let defaults = ModelParameters.defaults(isLocal: route.isLocal); let seed = defaults.seed.map(String.init) ?? ""
        _parameters = State(initialValue: defaults); _seedText = State(initialValue: seed)
        _savedParameters = State(initialValue: defaults); _savedSeedText = State(initialValue: seed)
        #if os(macOS)
        _selectedPreset = State(initialValue: AppleModelParameterPreset.matching(defaults))
        #else
        _reasoningPreference = State(initialValue: defaults.effectiveReasoningDisplayPreference)
        #endif
    }
    #if os(iOS)
    init(modelID: String, displayName: String, isLocal: Bool) { self.init(route: AppleModelParametersRoute(modelName: modelID, isLocal: isLocal, displayName: displayName)) }
    #endif

    private var hasLoadedSnapshot: Bool {
        #if os(macOS)
        localRevision != nil || remoteSnapshot != nil
        #else
        editingSnapshot != nil
        #endif
    }
    private var contextRange: ClosedRange<Int> {
        #if os(macOS)
        if route.isLocal, let profile = MacLocalModelProfile.resolve(route.modelName) { return profile.configurableContext }
        return route.isLocal ? ModelParameterLimits.localContextTokens : 512...ModelParameterLimits.remoteContextTokens.upperBound
        #else
        return route.isLocal ? 65_536...262_144 : ModelParameterLimits.remoteContextTokens
        #endif
    }
    #if os(iOS)
    private var normalizedParameters: ModelParameters {
        var draft = parameters
        draft.seed = ModelParameterNumberParser.integer(seedText)
        if reasoningPreference != (editingSnapshot?.parameters.effectiveReasoningDisplayPreference ?? "automatic") {
            draft.reasoningPreference = reasoningPreference
            draft.reasoningTier = nil
        }
        return draft
    }
    #endif

    private var validationMessage: String? {
        if !invalidNumericFields.isEmpty { return NSLocalizedString("model.parameters.invalid_values", value: "Check the displayed parameter ranges. Seed must be a whole number.", comment: "Invalid model parameters") }
        if let message = AppleModelParameterValidation.message(parameters: parameters, seedText: seedText, isLocal: route.isLocal, contextRange: contextRange) {
            return message
        }
        #if os(iOS)
        do { try editingSnapshot?.validateForSave(normalizedParameters) }
        catch { return error.localizedDescription }
        #endif
        return nil
    }

    var body: some View {
        platformShell
            .task(id: route) {
                #if os(iOS)
                await loadParameters(automatic: hasLoadedSnapshot)
                #else
                await loadParameters()
                #endif
            }
            .onCoreChange([.models]) {
                guard acceptsLiveUpdate else {
                    #if os(iOS)
                    pendingModelRefresh = true
                    #endif
                    return
                }
                Task { await loadParameters(automatic: true) }
            }
            #if os(iOS)
            .onChange(of: hasUnsavedChanges) { _, edited in
                guard !edited, pendingModelRefresh else { return }
                Task { await loadParameters(automatic: true) }
            }
            #endif
            .alert(NSLocalizedString("model.parameters.discard.title", value: "Discard parameter changes?", comment: ""), isPresented: $showsDiscardConfirmation) {
                Button(NSLocalizedString("model.parameters.discard.action", value: "Discard Changes", comment: ""), role: .destructive) {
                    if reloadAfterDiscard { reloadParameters() }
                    else {
                        #if os(macOS)
                        allowsDiscardClose = true
                        #endif
                        dismiss()
                    }
                    reloadAfterDiscard = false
                }
                Button(String(localized: "Keep Editing", table: "ModelCenter"), role: .cancel) { reloadAfterDiscard = false }
            } message: { Text(NSLocalizedString("model.parameters.discard.message", value: "Your model parameter changes have not been saved.", comment: "")) }
    }

    @ViewBuilder private var platformShell: some View {
        #if os(macOS)
        VStack(spacing: 0) {
            macHeader; Divider().opacity(0.55)
            if let saveError {
                MacInlineNotice(title: String(localized: "Could Not Save Parameters", table: "ModelCenter"), message: saveError, kind: .failure, actionTitle: String(localized: "Reload"), action: requestReload)
                    .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.top, MacDesignTokens.Spacing.md).transition(.opacity.combined(with: .move(edge: .top)))
            } else if invalidNumericFields.isEmpty, let validationMessage {
                MacInlineNotice(title: String(localized: "Review Parameters", table: "ModelCenter"), message: validationMessage, kind: .warning)
                    .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.top, MacDesignTokens.Spacing.md).transition(.opacity.combined(with: .move(edge: .top)))
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    limitsCard; outputCard
                    DisclosureGroup(String(localized: "Advanced", table: "ModelCenter"), isExpanded: $showAdvanced) {
                        VStack(alignment: .leading, spacing: 14) { presetCard; samplingCard; behaviorCard }.padding(.top, 8)
                    }.font(.headline).disclosureGroupStyle(AppleFullRowDisclosureStyle(isCard: true))
                }.frame(maxWidth: 720).padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.vertical, MacDesignTokens.Spacing.xl).frame(maxWidth: .infinity)
            }.disabled(isLoading || isSaving || !hasLoadedSnapshot)
        }
        .background(MacPageBackground())
        .background(MacEditorWindowCloseGuard(shouldPreventClose: { hasUnsavedChanges && !allowsDiscardClose }, onCloseAttempt: requestDismiss).frame(width: 0, height: 0))
        .animation(.easeInOut(duration: 0.2), value: saveError).animation(.easeInOut(duration: 0.2), value: validationMessage)
        #else
        ScrollViewReader { reader in
            ScrollView {
                VStack(alignment: .leading, spacing: DesignTokens.spacing_lg) {
                    iosScope
                    Group {
                        limitsCard; outputCard
                        NolaCard {
                            DisclosureGroup(isExpanded: $showAdvanced) {
                                VStack(alignment: .leading, spacing: DesignTokens.spacing_lg) { samplingCard; behaviorCard }.padding(.top, DesignTokens.spacing_sm)
                            } label: { sectionLabel(String(localized: "model.parameters.advanced"), icon: "nola-settings") }
                            .disclosureGroupStyle(AppleFullRowDisclosureStyle())
                        }
                    }.disabled(!hasLoadedSnapshot)
                }.padding(.horizontal, DesignTokens.spacing_lg).padding(.top, DesignTokens.spacing_lg).padding(.bottom, DesignTokens.spacing_md)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(DesignTokens.backgroundColor.ignoresSafeArea())
            .safeAreaInset(edge: .bottom, spacing: 0) {
                // A budget warning can change on every digit. Only a taller bar reduces the viewport.
                iosActionBar.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                    let previousHeight = actionBarHeight
                    actionBarHeight = height
                    guard height > previousHeight, let focusedField else { return }
                    reader.scrollTo(focusedField, anchor: .center)
                }
            }
            .onChange(of: focusedField) { _, field in
                if let field { reader.scrollTo(field, anchor: .center) }
            }
        }
        .navigationTitle(L10n.format("model.parameters.navigation_title_format", route.displayTitle)).navigationBarTitleDisplayMode(.inline).navigationBarBackButtonHidden(true)
        .background { ChatNavigationGestureBridge(isEnabled: !hasUnsavedChanges).frame(width: 0, height: 0) }
        .interactiveDismissDisabled(hasUnsavedChanges).toolbar { ToolbarItem(placement: .cancellationAction) { Button(L10n.close, action: requestDismiss) } }
        #endif
    }

    #if os(macOS)
    private var macHeader: some View {
        HStack(spacing: 13) {
            MacIconTile(symbol: route.isLocal ? "cpu.fill" : "cloud.fill", tint: route.isLocal ? MacDesignColor.success : MacDesignColor.brand, size: MacDesignTokens.Control.featureIcon)
            VStack(alignment: .leading, spacing: 3) {
                Text(route.displayTitle).font(.system(size: 21, weight: .semibold, design: .rounded)).lineLimit(1).truncationMode(.middle).help(route.displayTitle)
                Text(route.isLocal ? String(localized: "Local MLX inference parameters", table: "ModelCenter") : String(localized: "API request parameters", table: "ModelCenter")).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
            }
            Spacer()
            ViewThatFits(in: .horizontal) { HStack(spacing: 8) { macHeaderActions }; VStack(alignment: .trailing, spacing: 7) { macHeaderActions } }
        }.padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.vertical, MacDesignTokens.Spacing.lg).background(MacDesignColor.chrome.opacity(0.96)).animation(.easeInOut(duration: 0.18), value: saved)
    }

    @ViewBuilder private var macHeaderActions: some View {
        ZStack(alignment: .trailing) {
            Label(String(localized: "mac.model_parameters.saved"), systemImage: "checkmark.circle.fill").foregroundStyle(Color("NolaSuccess")).opacity(saved ? 1 : 0)
            Label(String(localized: "mac.model_parameters.unsaved"), systemImage: "circle.fill").foregroundStyle(Color("NolaWarning")).opacity(hasUnsavedChanges && !saved ? 1 : 0)
        }.font(.caption.weight(.medium)).fixedSize(horizontal: true, vertical: false).accessibilityHidden(!saved && !hasUnsavedChanges)
        Button(String(localized: "mac.model_parameters.reset"), action: reset).buttonStyle(MacActionButtonStyle()).disabled(isLoading || isSaving || !hasLoadedSnapshot)
        Button(String(localized: "mac.model_parameters.save"), action: save).buttonStyle(.nolaProminent).keyboardShortcut("s", modifiers: .command).disabled(isLoading || isSaving || !hasUnsavedChanges || validationMessage != nil || !hasLoadedSnapshot)
        Button(String(localized: "mac.model_parameters.done"), action: requestDismiss).buttonStyle(MacActionButtonStyle()).keyboardShortcut(.cancelAction)
    }

    private var presetCard: some View {
        parameterCard(title: String(localized: "Parameter Profile", table: "ModelCenter"), symbol: "nola-sparkle") {
            Picker(String(localized: "Parameter Profile", table: "ModelCenter"), selection: Binding(get: { selectedPreset }, set: { preset in
                selectedPreset = preset; preset.apply(to: &parameters)
                if preset != .custom { for k in [FieldKey.temperature, .topP] { numericText.removeValue(forKey: k); invalidNumericFields.remove(k) } }
                saved = false
            })) { ForEach(AppleModelParameterPreset.allCases) { Text($0.title).tag($0) } }.labelsHidden().pickerStyle(.segmented)
            Text(selectedPreset.detail).font(.caption).foregroundStyle(.secondary)
        }
    }
    #else
    private var iosScope: some View {
        VStack(alignment: .leading, spacing: DesignTokens.spacing_sm) {
            sectionLabel(route.isLocal ? String(localized: "model.parameters.local_title") : String(localized: "model.parameters.cloud_title"),
                         icon: route.isLocal ? "nola-phone" : "nola-cloud")
            Text("chat.more_settings.model_output.footer")
                .font(.subheadline).foregroundStyle(.primary)
            if route.isLocal {
                Text("model.parameters.local_hint").font(.footnote).foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, DesignTokens.spacing_xs)
        .fixedSize(horizontal: false, vertical: true)
    }

    private var iosActionBar: some View {
        let message = validationMessage
        return VStack(alignment: .leading, spacing: DesignTokens.spacing_sm) {
            if let saveError {
                Text(saveError).font(.callout).foregroundStyle(DesignTokens.dangerColor).fixedSize(horizontal: false, vertical: true)
                Button(action: requestReload) {
                    Label(String(localized: "settings.logs.reload"), systemImage: "arrow.clockwise")
                        .font(.subheadline.weight(.semibold))
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.vertical, DesignTokens.spacing_sm)
                        .frame(maxWidth: .infinity, minHeight: 44)
                }
                .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 12, horizontalPadding: 14))
                .accessibilityIdentifier("model-parameters-reload")
            }
            if hasLoadedSnapshot, invalidNumericFields.isEmpty, let message {
                Text(message).font(.callout).foregroundStyle(DesignTokens.dangerColor)
                    .fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("model-parameter-validation")
            }
            iosActions(canSave: hasLoadedSnapshot && !hasSaveConflict && hasUnsavedChanges && message == nil)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, DesignTokens.spacing_lg)
        .padding(.vertical, DesignTokens.spacing_sm)
        .background(DesignTokens.backgroundColor)
        .overlay(alignment: .top) { NolaDivider() }
    }

    private func iosActions(canSave: Bool) -> some View {
        let layout = dynamicTypeSize.isAccessibilitySize ? AnyLayout(VStackLayout(spacing: DesignTokens.spacing_sm)) : AnyLayout(HStackLayout(spacing: DesignTokens.spacing_sm))
        return layout {
            Button(action: save) {
                Text(L10n.modelParametersSave).font(.subheadline.weight(.semibold))
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, minHeight: 44)
            }
            .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 12)).disabled(!canSave)
            .accessibilityIdentifier("model-parameters-save")
            Button(action: reset) {
                Text(L10n.modelParametersResetDefaults).font(.subheadline.weight(.medium))
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, minHeight: 44)
            }
            .buttonStyle(NolaSecondaryButtonStyle(cornerRadius: 12)).disabled(!hasLoadedSnapshot || hasSaveConflict)
            if focusedField != nil {
                NolaKeyboardDismissButton { focusedField = nil }
                    .accessibilityIdentifier("model-parameters-dismiss-keyboard")
            }
        }.multilineTextAlignment(.center)
    }
    #endif

    private var limitsCard: some View {
        parameterCard(title: NSLocalizedString("model.parameters.limits", value: "Context & Output", comment: ""), symbol: "nola-overview") {
            integerRow(.context, String(localized: "model.parameters.context"), $parameters.maxContextLength, contextRange, tokenUnit, "model-parameter-context")
            #if os(iOS)
            if route.isLocal { Label(NSLocalizedString("model.parameters.local_context_memory_hint", value: "64K is the recommended context target. Memory use also depends on model architecture and KV-cache precision; choose 0.8B for constrained devices and 4B for higher-memory devices.", comment: ""), systemImage: "memorychip").font(.caption).foregroundStyle(.secondary) }
            #endif
            rowDivider
            optionalIntegerRow(.compactThreshold, NSLocalizedString("model.parameters.compact_threshold", value: "Compaction Threshold", comment: ""), $parameters.compactThresholdTokens, 1_024...contextRange.upperBound, tokenUnit, NSLocalizedString("model.parameters.compact_threshold_placeholder", value: "Auto (85%)", comment: ""), "model-parameter-compact-threshold")
            rowDivider
            integerRow(.output, NSLocalizedString("model.parameters.max_output", value: "Max Output", comment: ""), $parameters.maxOutputTokens, ModelParameterLimits.outputTokens, tokenUnit, "model-parameter-output")
        }
    }

    private var samplingCard: some View {
        parameterCard(title: String(localized: "model.parameters.sampling"), symbol: "nola-tune") {
            decimalRow(.temperature, String(localized: "model.parameters.temperature"), presetTrackingBinding($parameters.temperature), 0...2, NSLocalizedString("chat.more_settings.temperature.hint", value: "Higher values are more varied; lower values are more stable.", comment: ""), "model-parameter-temperature")
            rowDivider
            decimalRow(.topP, String(localized: "model.parameters.top_p"), presetTrackingBinding($parameters.topP), 0...1, NSLocalizedString("chat.more_settings.top_p.hint", value: "Controls the cumulative probability mass of candidate tokens.", comment: ""), "model-parameter-topP")
            rowDivider
            if route.isLocal { integerRow(.topK, String(localized: "model.parameters.top_k"), Binding(get: { LocalSamplingSettings(parameters: parameters).topK }, set: { parameters.topK = $0 }), 1...100, candidateUnit, "model-parameter-topK") }
            else { optionalIntegerRow(.remoteTopK, String(localized: "model.parameters.top_k"), $parameters.topK, 1...1_000, candidateUnit, NSLocalizedString("model.parameters.optional", value: "Optional", comment: ""), "model-parameter-remote-top-k") }
        }
    }

    private var behaviorCard: some View {
        parameterCard(title: NSLocalizedString("model.parameters.behavior", value: "Repetition & Penalties", comment: ""), symbol: "nola-activity") {
            decimalRow(.presence, NSLocalizedString("model.parameters.presence_penalty", value: "Presence Penalty", comment: ""), $parameters.presencePenalty, -2...2, NSLocalizedString("model.parameters.presence_penalty.hint", value: "Encourages the model to introduce new topics.", comment: ""), "model-parameter-presence")
            rowDivider
            decimalRow(.frequency, NSLocalizedString("model.parameters.frequency_penalty", value: "Frequency Penalty", comment: ""), $parameters.frequencyPenalty, -2...2, NSLocalizedString("model.parameters.frequency_penalty.hint", value: "Reduces repeated words and phrases.", comment: ""), "model-parameter-frequency")
            if route.isLocal {
                rowDivider
                decimalRow(.repetition, NSLocalizedString("model.parameters.repetition_penalty", value: "Repetition Penalty", comment: ""), Binding(get: { LocalSamplingSettings(parameters: parameters).repetitionPenalty }, set: { parameters.repetitionPenalty = $0 }), 0.8...1.4, NSLocalizedString("model.parameters.repetition_penalty.hint", value: "Controls repetition for local inference.", comment: ""), "model-parameter-repetition")
            }
            #if os(macOS)
            rowDivider
            responsiveRow(title: String(localized: "mac.model_parameters.seed"), detail: String(localized: "mac.model_parameters.seed_hint")) {
                TextField(String(localized: "mac.model_parameters.optional"), text: $seedText).textFieldStyle(.roundedBorder).multilineTextAlignment(.trailing).accessibilityIdentifier("model-parameter-seed")
            }
            #endif
        }
    }

    private var outputCard: some View {
        parameterCard(title: NSLocalizedString("model.parameters.output", value: "Output Controls", comment: ""), symbol: "nola-chat") {
            #if os(macOS)
            if route.isLocal { Label(String(localized: "Parameters apply the next time the model starts.", table: "ModelCenter"), systemImage: "power").font(.caption.weight(.medium)).foregroundStyle(.secondary); rowDivider }
            Toggle(String(localized: "mac.model_parameters.stream"), isOn: $parameters.streamOutput).toggleStyle(.macSwitch)
            Toggle(String(localized: "mac.model_parameters.thinking"), isOn: $parameters.showThinking).toggleStyle(.macSwitch)
            rowDivider
            VStack(alignment: .leading, spacing: 7) {
                Text(String(localized: "mac.model_parameters.custom_prompt")).font(.subheadline.weight(.medium))
                macEditorBox($parameters.customSystemPrompt, font: .body, minHeight: 92).accessibilityIdentifier("model-parameters-system-prompt")
            }
            rowDivider
            VStack(alignment: .leading, spacing: 7) {
                Text(String(localized: "mac.model_parameters.stop_sequences")).font(.subheadline.weight(.medium))
                Text(String(localized: "mac.model_parameters.stop_hint")).font(.caption).foregroundStyle(.secondary)
                macEditorBox($parameters.stopSequences, font: .system(.body, design: .monospaced), minHeight: 70)
            }
            #else
            Picker(NSLocalizedString("model.parameters.response_style", value: "Response Style", comment: ""), selection: $parameters.responseStyle) { ForEach(PromptResponseStyle.allCases) { Text($0.displayName).tag($0) } }.pickerStyle(.segmented)
            Text(NSLocalizedString("model.parameters.response_style.hint", value: "Only the selected response style prompt is injected into the system prompt. You can also switch it temporarily in a new chat.", comment: "")).font(.caption).foregroundColor(.secondary)
            TextEditor(text: $parameters.customSystemPrompt).accessibilityIdentifier("model-parameters-system-prompt").focused($focusedField, equals: .systemPrompt)
                .frame(minHeight: 100).font(.body).padding(DesignTokens.spacing_sm).scrollContentBackground(.hidden)
                .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1) }
                .id(FieldKey.systemPrompt)
            Text(NSLocalizedString("model.parameters.custom_system_prompt.hint", value: "可选：追加到内置 system prompt 后。建议写稳定的长期偏好（例如输出格式、语气、优先级）。", comment: "")).font(.caption).foregroundColor(.secondary)
            Toggle(L10n.modelParametersStreamOutput, isOn: $parameters.streamOutput)
            if !route.isLocal && !reasoningEfforts.isEmpty {
                HStack {
                    Text(ReasoningEffortPresentation.title); Spacer(minLength: 12)
                    Picker(ReasoningEffortPresentation.title, selection: $reasoningPreference) {
                        Text(ReasoningEffortPresentation.label("automatic")).tag("automatic")
                        ForEach(reasoningEfforts, id: \.self) { Text(ReasoningEffortPresentation.label($0)).tag($0) }
                        if reasoningPreference != "automatic", !reasoningEfforts.contains(reasoningPreference) { Text(ReasoningEffortPresentation.label(reasoningPreference)).tag(reasoningPreference) }
                    }.labelsHidden().accessibilityIdentifier("model-parameters-reasoning")
                }.frame(minHeight: 44)
            }
            Toggle(L10n.modelParametersShowThinking, isOn: $parameters.showThinking)
            Text(NSLocalizedString("model.parameters.show_thinking.hint", value: "Shows available reasoning summaries. Turning this off does not change the selected reasoning effort.", comment: "")).font(.caption).foregroundColor(.secondary)
            numericFieldRow(field: .seed, title: String(localized: "model.parameters.seed.optional"),
                            detail: "", placeholder: "", text: $seedText, allowNegative: true,
                            decimal: false, id: "model-parameter-seed")
            Text(String(localized: "model.parameters.stop_sequences")).font(.subheadline)
            TextField("", text: $parameters.stopSequences, axis: .vertical)
                .focused($focusedField, equals: .stopSequences).lineLimit(2...5).nolaInputFieldSurface().textInputAutocapitalization(.never).autocorrectionDisabled()
                .accessibilityLabel(String(localized: "model.parameters.stop_sequences"))
                .id(FieldKey.stopSequences)
            Text(String(localized: "model.parameters.stop_sequences.hint")).font(.caption).foregroundColor(.secondary)
            #endif
        }
    }

    #if os(macOS)
    private func macEditorBox(_ text: Binding<String>, font: Font, minHeight: CGFloat) -> some View {
        TextEditor(text: text).font(font).frame(minHeight: minHeight).padding(7).scrollContentBackground(.hidden)
            .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 9))
            .overlay { RoundedRectangle(cornerRadius: 9).stroke(Color.primary.opacity(0.08), lineWidth: 0.5) }
    }
    #endif

    private var tokenUnit: String {
        #if os(macOS)
        String(localized: "mac.model_parameters.unit.tokens")
        #else
        "tokens"
        #endif
    }
    private var candidateUnit: String {
        #if os(macOS)
        String(localized: "mac.model_parameters.unit.candidates")
        #else
        ""
        #endif
    }
    @ViewBuilder private var rowDivider: some View {
        #if os(macOS)
        Divider().opacity(0.45)
        #endif
    }

    private func sectionLabel(_ title: String, icon: String) -> some View {
        HStack(spacing: 8) {
            Image(icon).renderingMode(.template).resizable().scaledToFit()
                .frame(width: 17, height: 17).accessibilityHidden(true)
            Text(verbatim: title).font(.headline)
        }
        .foregroundStyle(.primary)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func parameterCard<Content: View>(title: String, symbol: String, @ViewBuilder content: () -> Content) -> some View {
        #if os(macOS)
        VStack(alignment: .leading, spacing: 12) { sectionLabel(title, icon: symbol); content() }.padding(16).macPanel()
        #else
        NolaCard { sectionLabel(title, icon: symbol); content() }
        #endif
    }

    private func integerRow(_ field: FieldKey, _ title: String, _ value: Binding<Int>, _ range: ClosedRange<Int>, _ unit: String, _ id: String) -> some View {
        numericFieldRow(field: field, title: title, detail: "\(range.lowerBound.formatted(.number))–\(range.upperBound.formatted(.number))\(unit.isEmpty ? "" : " \(unit)")", placeholder: title, text: Binding(
            get: { numericText[field] ?? String(value.wrappedValue) },
            set: { t in numericText[field] = t; if let p = ModelParameterNumberParser.integer(t), range.contains(p) { value.wrappedValue = p; invalidNumericFields.remove(field) } else { invalidNumericFields.insert(field) } }
        ), allowNegative: false, decimal: false, id: id)
    }

    private func optionalIntegerRow(_ field: FieldKey, _ title: String, _ value: Binding<Int?>, _ range: ClosedRange<Int>, _ unit: String, _ placeholder: String, _ id: String) -> some View {
        numericFieldRow(field: field, title: title, detail: "\(range.lowerBound.formatted(.number))–\(range.upperBound.formatted(.number))\(unit.isEmpty ? "" : " \(unit)")", placeholder: placeholder, text: Binding(
            get: { numericText[field] ?? value.wrappedValue.map(String.init) ?? "" },
            set: { text in
                numericText[field] = text; let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
                if t.isEmpty { value.wrappedValue = nil; invalidNumericFields.remove(field) }
                else if let p = ModelParameterNumberParser.integer(t), range.contains(p) { value.wrappedValue = p; invalidNumericFields.remove(field) }
                else { invalidNumericFields.insert(field) }
            }
        ), allowNegative: false, decimal: false, id: id)
    }

    private func decimalRow(_ field: FieldKey, _ title: String, _ value: Binding<Double>, _ range: ClosedRange<Double>, _ hint: String, _ id: String) -> some View {
        let rangeLabel = "\(range.lowerBound.formatted())–\(range.upperBound.formatted())"
        #if os(iOS)
        let detail = "\(hint)\n\(rangeLabel)"
        #else
        let detail = rangeLabel
        #endif
        return numericFieldRow(field: field, title: title, detail: detail, placeholder: title, text: Binding(
            get: { numericText[field] ?? String(value.wrappedValue) },
            set: { t in numericText[field] = t; if let p = ModelParameterNumberParser.decimal(t), range.contains(p) { value.wrappedValue = p; invalidNumericFields.remove(field) } else { invalidNumericFields.insert(field) } }
        ), allowNegative: range.lowerBound < 0, decimal: true, id: id)
    }

    private func numericFieldRow(field: FieldKey, title: String, detail: String, placeholder: String, text: Binding<String>, allowNegative: Bool, decimal: Bool, id: String) -> some View {
        let invalid = invalidNumericFields.contains(field)
        #if os(macOS)
        let danger = MacDesignColor.danger
        #else
        let danger = DesignTokens.dangerColor
        #endif
        return responsiveRow(title: title, detail: detail, invalidField: invalid ? field : nil) {
            TextField(placeholder, text: text).focused($focusedField, equals: field).foregroundStyle(invalid ? danger : Color.primary).multilineTextAlignment(.trailing).monospacedDigit()
                #if os(macOS)
                .textFieldStyle(.roundedBorder)
                #else
                .keyboardType(allowNegative ? .numbersAndPunctuation : (decimal ? .decimalPad : .numberPad))
                .textInputAutocapitalization(.never).autocorrectionDisabled().nolaInputFieldSurface().frame(width: 112)
                .id(field)
                #endif
                .accessibilityLabel(title)
                .accessibilityIdentifier(id)
        }
    }

    private func responsiveRow<Control: View>(title: String, detail: String, invalidField: FieldKey? = nil, @ViewBuilder control: () -> Control) -> some View {
        #if os(macOS)
        let desc = VStack(alignment: .leading, spacing: 3) {
            Text(title).font(.subheadline.weight(.medium))
            Text(detail).font(.caption).foregroundStyle(invalidField != nil ? MacDesignColor.danger : .secondary).fixedSize(horizontal: false, vertical: true)
        }
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: 20) { desc; Spacer(minLength: 12); control().frame(minWidth: 110, idealWidth: 150, maxWidth: 170) }
            VStack(alignment: .leading, spacing: 10) { desc; control().frame(maxWidth: .infinity) }
        }
        #else
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: DesignTokens.spacing_sm))
            : AnyLayout(HStackLayout(spacing: DesignTokens.spacing_md))
        return layout {
            VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
                Text(title).font(.subheadline).foregroundStyle(.primary)
                let hint = Text(detail).font(.footnote).fixedSize(horizontal: false, vertical: true)
                if let invalidField {
                    let first = invalidNumericFields.min { $0.rawValue < $1.rawValue }
                    hint.foregroundStyle(DesignTokens.dangerColor)
                        .accessibilityIdentifier(invalidField == first ? "model-parameter-validation" : "model-parameter-validation-\(invalidField.rawValue)")
                } else if !detail.isEmpty {
                    hint.foregroundStyle(.secondary)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
            control().accessibilityHint(Text(detail))
        }
        #endif
    }

    private func presetTrackingBinding(_ value: Binding<Double>) -> Binding<Double> {
        Binding(get: { value.wrappedValue }, set: {
            value.wrappedValue = $0
            #if os(macOS)
            selectedPreset = AppleModelParameterPreset.matching(parameters)
            #endif
        })
    }

    private var hasUnsavedChanges: Bool {
        #if os(macOS)
        !numericText.isEmpty || parameters != savedParameters || seedText != savedSeedText
        #else
        initialSignature.map { currentFingerprint != $0 } ?? false
        #endif
    }

    #if os(iOS)
    private var currentFingerprint: ModelParameterDraftFingerprint {
        let topK = String(LocalSamplingSettings(parameters: parameters).topK), rep = String(LocalSamplingSettings(parameters: parameters).repetitionPenalty)
        return ModelParameterDraftFingerprint(
            values: [String(parameters.maxContextLength), parameters.compactThresholdTokens.map(String.init) ?? "", String(parameters.maxOutputTokens), topK, parameters.topK.map(String.init) ?? "", String(parameters.topP), String(parameters.temperature), String(parameters.presencePenalty), String(parameters.frequencyPenalty), rep, seedText, parameters.stopSequences, reasoningPreference, String(parameters.showThinking), String(parameters.streamOutput), String(describing: parameters.responseStyle), parameters.customSystemPrompt],
            numericInput: Dictionary(uniqueKeysWithValues: numericText.map { ($0.key.rawValue, $0.value) }),
            displayedNumbers: [FieldKey.context.rawValue: String(parameters.maxContextLength), FieldKey.output.rawValue: String(parameters.maxOutputTokens),
                               FieldKey.compactThreshold.rawValue: parameters.compactThresholdTokens.map(String.init) ?? "",
                               FieldKey.remoteTopK.rawValue: parameters.topK.map(String.init) ?? "",
                               FieldKey.topK.rawValue: topK, FieldKey.topP.rawValue: String(parameters.topP), FieldKey.temperature.rawValue: String(parameters.temperature), FieldKey.presence.rawValue: String(parameters.presencePenalty), FieldKey.frequency.rawValue: String(parameters.frequencyPenalty), FieldKey.repetition.rawValue: rep]
        )
    }
    #endif

    private func requestDismiss() { reloadAfterDiscard = false; if hasUnsavedChanges { showsDiscardConfirmation = true } else { dismiss() } }
    private func requestReload() { if hasUnsavedChanges { reloadAfterDiscard = true; showsDiscardConfirmation = true } else { reloadParameters() } }
    private func reloadParameters() { Task { @MainActor in await loadParameters() } }

    private func reset() {
        numericText = [:]; invalidNumericFields = []
        #if os(macOS)
        parameters = (route.isLocal ? MacLocalModelProfile.resolve(route.modelName)?.defaultParameters : nil) ?? ModelParameters.defaults(isLocal: route.isLocal)
        seedText = ""; saved = false; selectedPreset = AppleModelParameterPreset.matching(parameters)
        #else
        let defaults = ModelParameters.defaults(isLocal: route.isLocal)
        parameters = defaults; seedText = defaults.seed.map(String.init) ?? ""; reasoningPreference = defaults.effectiveReasoningDisplayPreference
        #endif
    }

    private func save() {
        #if os(macOS)
        guard validationMessage == nil else { saveError = validationMessage; return }
        var normalized = parameters; normalized.seed = Int(seedText.trimmingCharacters(in: .whitespacesAndNewlines))
        guard !isSaving, !isLoading else { return }
        normalized.customSystemPrompt = normalized.customSystemPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
        let capturedSeed = seedText, route = self.route, expLocal = localRevision, capRemote = remoteSnapshot
        isSaving = true; saveError = nil
        Task { @MainActor in
            defer { isSaving = false }
            do {
                if route.isLocal, let profile = MacLocalModelProfile.resolve(route.modelName) {
                    guard let expLocal else { throw MacApplicationServiceError.invalidResponse }
                    localRevision = try await Task.detached(priority: .userInitiated) { try MacLocalModelConfigurationStore.persistParameters(normalized, for: profile, expectedRevision: expLocal) }.value
                } else {
                    guard let capRemote else { throw MacApplicationServiceError.invalidResponse }
                    let store = ModelParametersStore.shared
                    remoteSnapshot = try await Task.detached(priority: .userInitiated) {
                        try store.commitParameters(normalized, snapshot: capRemote)
                    }.value
                }
                parameters = normalized; savedParameters = normalized; numericText = [:]; invalidNumericFields = []
                seedText = capturedSeed; savedSeedText = capturedSeed; NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
                saved = true; feedbackID = UUID(); let fid = feedbackID
                Task { try? await Task.sleep(for: .seconds(1.4)); if feedbackID == fid { saved = false } }
            } catch MacApplicationServiceError.revisionConflict {
                saveError = String(localized: "model.parameters.changed_elsewhere")
            } catch { saveError = error.localizedDescription }
        }
        #else
        guard !hasSaveConflict, hasUnsavedChanges, validationMessage == nil else { return }
        saveError = nil
        do {
            guard let editingSnapshot else { throw IOSApplicationRuntimeError.invalidResponse }
            try ModelParametersStore.shared.saveParameters(normalizedParameters, snapshot: editingSnapshot)
            container.reconfigureIfPossible(); dismiss()
        } catch IOSApplicationRuntimeError.revisionConflict {
            hasSaveConflict = true
            pendingModelRefresh = true
            saveError = String(localized: "model.parameters.changed_elsewhere")
        } catch { saveError = error.localizedDescription }
        #endif
    }

    private var acceptsLiveUpdate: Bool {
        #if os(macOS)
        guard !isSaving, !isLoading else { return false }
        #endif
        return !hasUnsavedChanges
    }

    @MainActor private func loadParameters(automatic: Bool = false) async {
        #if os(iOS)
        // Keep this pending if editing starts while the snapshot is being read.
        if automatic { pendingModelRefresh = true }
        let draftAtStart = currentFingerprint
        #endif
        guard !automatic || acceptsLiveUpdate else { return }
        loadGeneration &+= 1
        let generation = loadGeneration, route = self.route, store = ModelParametersStore.shared
        // Another page can write during a read. Never replace a draft started in the meantime.
        func isCurrent() -> Bool {
            guard !Task.isCancelled, loadGeneration == generation else { return false }
            #if os(iOS)
            guard acceptsLiveUpdate || (!automatic && currentFingerprint == draftAtStart) else {
                pendingModelRefresh = true
                return false
            }
            pendingModelRefresh = false
            return true
            #else
            return !automatic || acceptsLiveUpdate
            #endif
        }
        #if os(macOS)
        if !automatic { isLoading = true }
        defer { if !automatic, loadGeneration == generation { isLoading = false } }
        #endif
        do {
            #if os(macOS)
            let loaded = try await Task.detached(priority: .userInitiated) { () -> LoadedSnapshot in
                if route.isLocal, let profile = MacLocalModelProfile.resolve(route.modelName) {
                    return .local(try MacLocalModelConfigurationStore.loadParameterSnapshot(for: profile))
                }
                return .remote(try store.parameterSnapshot(for: route.modelName))
            }.value
            guard isCurrent() else { return }
            let refreshed: ModelParameters
            switch loaded {
            case .local(let snapshot):
                refreshed = snapshot.parameters
                localRevision = snapshot.revision
                remoteSnapshot = nil
            case .remote(let snapshot):
                refreshed = snapshot.parameters
                remoteSnapshot = snapshot
                localRevision = nil
            }
            if automatic && refreshed == savedParameters && saveError == nil { return }
            selectedPreset = AppleModelParameterPreset.matching(refreshed)
            saved = false
            #else
            let loaded = try await Task.detached(priority: .userInitiated) {
                let snapshot = try store.parameterSnapshot(for: route.modelName)
                return (snapshot, try store.reasoningEfforts(for: snapshot))
            }.value
            guard isCurrent() else { return }
            editingSnapshot = loaded.0
            hasSaveConflict = false
            reasoningEfforts = loaded.1
            let refreshed = loaded.0.parameters
            reasoningPreference = refreshed.effectiveReasoningDisplayPreference
            #endif
            parameters = refreshed
            savedParameters = refreshed
            seedText = refreshed.seed.map(String.init) ?? ""
            savedSeedText = seedText
            numericText = [:]
            invalidNumericFields = []
            saveError = nil
            #if os(iOS)
            initialSignature = currentFingerprint
            #endif
        } catch {
            if isCurrent() { saveError = error.localizedDescription }
        }
    }
}

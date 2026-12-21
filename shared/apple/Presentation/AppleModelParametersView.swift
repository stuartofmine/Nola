// SPDX-License-Identifier: Apache-2.0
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
    var parameters: ModelParameters
    var text: [String: String] = [:]
    var invalidFields: Set<String> = []
    private let baseline: ModelParameters
    var isEdited: Bool { parameters != baseline || !invalidFields.isEmpty }

    init(parameters: ModelParameters) {
        self.parameters = parameters
        self.baseline = parameters
    }

    mutating func update(_ input: String, field: String, integer keyPath: WritableKeyPath<ModelParameters, Int>, range: ClosedRange<Int>) {
        text[field] = input
        guard let value = ModelParameterNumberParser.integer(input), range.contains(value) else { invalidFields.insert(field); return }
        parameters[keyPath: keyPath] = value; invalidFields.remove(field)
    }

    mutating func update(_ input: String, field: String, decimal keyPath: WritableKeyPath<ModelParameters, Double>, range: ClosedRange<Double>) {
        text[field] = input
        guard let value = ModelParameterNumberParser.decimal(input), range.contains(value) else { invalidFields.insert(field); return }
        parameters[keyPath: keyPath] = value; invalidFields.remove(field)
    }
}

nonisolated struct ModelParameterDraftFingerprint: Equatable {
    private let values: [String]
    private let displayedNumbers: [String: String]

    init(values: [String], numericInput: [String: String], displayedNumbers: [String: String]) {
        self.values = values
        self.displayedNumbers = displayedNumbers.merging(numericInput) { _, draft in draft }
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

    func apply(to parameters: inout ModelParameters) {
        switch self {
        case .precise: parameters.temperature = 0.2; parameters.topP = 0.8
        case .balanced: parameters.temperature = 0.7; parameters.topP = 0.9
        case .creative: parameters.temperature = 1.0; parameters.topP = 0.95
        case .custom: break
        }
    }

    static func matching(_ parameters: ModelParameters) -> Self {
        let pairs: [(Self, Double, Double)] = [(.precise, 0.2, 0.8), (.balanced, 0.7, 0.9), (.creative, 1.0, 0.95)]
        return pairs.first { abs(parameters.temperature - $0.1) < 0.001 && abs(parameters.topP - $0.2) < 0.001 }?.0 ?? .custom
    }
}

nonisolated struct AppleModelParametersRoute: Codable, Hashable {
    let modelName: String
    let isLocal: Bool
    let displayName: String?

    init(modelName: String, isLocal: Bool, displayName: String? = nil) {
        self.modelName = modelName; self.isLocal = isLocal; self.displayName = displayName
    }

    var displayTitle: String {
        let label = displayName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return label.isEmpty ? modelName : label
    }

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.modelName == rhs.modelName && lhs.isLocal == rhs.isLocal }
    func hash(into hasher: inout Hasher) { hasher.combine(modelName); hasher.combine(isLocal) }
}

enum AppleModelParameterValidation {
    static func message(parameters: ModelParameters, seedText: String, isLocal: Bool, contextRange: ClosedRange<Int>) -> String? {
        let rangeFmt = String(localized: "%@ must be between %@ and %@.", table: "ModelCenter")
        if !contextRange.contains(parameters.maxContextLength) {
            return String(format: rangeFmt, String(localized: "model.parameters.context"), contextRange.lowerBound.formatted(.number), contextRange.upperBound.formatted(.number))
        }
        if !ModelParameterLimits.outputTokens.contains(parameters.maxOutputTokens) {
            return String(format: rangeFmt, String(localized: "model.parameters.max_output"), 64.formatted(.number), ModelParameterLimits.outputTokens.upperBound.formatted(.number))
        }
        if let topK = parameters.topK, topK < 1 {
            return String(format: String(localized: "%@ must be at least %@.", table: "ModelCenter"), String(localized: "model.parameters.top_k"), 1.formatted(.number))
        }
        for (field, value, range) in [
            (String(localized: "model.parameters.temperature"), parameters.temperature, 0.0...2.0),
            (String(localized: "model.parameters.top_p"), parameters.topP, 0.0...1.0),
            (String(localized: "model.parameters.presence_penalty"), parameters.presencePenalty, -2.0...2.0),
            (String(localized: "model.parameters.frequency_penalty"), parameters.frequencyPenalty, -2.0...2.0),
        ] where !range.contains(value) {
            return String(format: rangeFmt, field, range.lowerBound.formatted(.number), range.upperBound.formatted(.number))
        }
        if let penalty = parameters.repetitionPenalty, !(0.8...1.4).contains(penalty) {
            return String(format: rangeFmt, String(localized: "model.parameters.repetition_penalty"), (0.8).formatted(.number), (1.4).formatted(.number))
        }
        let normalizedSeed = seedText.trimmingCharacters(in: .whitespacesAndNewlines)
        if !normalizedSeed.isEmpty, Int(normalizedSeed) == nil {
            return String(localized: "Seed must be a whole number.", table: "ModelCenter")
        }
        return nil
    }
}

struct AppleModelParametersView: View {
    private enum FieldKey: String, Hashable {
        case context, compactThreshold, output, temperature, topP, topK, remoteTopK, presence, frequency, repetition
        case systemPrompt, seed, stopSequences
    }

    #if os(macOS)
    private nonisolated struct RemoteParameterSnapshot: Sendable {
        let parameters: ModelParameters
        let profile: MacCanonicalModelProfile
        let revision: UInt64
    }
    private nonisolated enum LoadedSnapshot: Sendable {
        case local(MacLocalModelConfigurationStore.ParameterSnapshot)
        case remote(RemoteParameterSnapshot)
    }
    private nonisolated static func loadSnapshotOffMainActor(route: AppleModelParametersRoute) throws -> LoadedSnapshot {
        if route.isLocal, let profile = MacLocalModelProfile.resolve(route.modelName) {
            return .local(try MacLocalModelConfigurationStore.loadParameterSnapshot(for: profile))
        }
        let port = MacApplicationPort.shared
        let profile: MacCanonicalModelProfile? = try port.modelProfile(route.modelName) ?? {
            let matches = try port.listModelProfiles().filter { $0.modelName == route.modelName && $0.deletedAtMs == nil }
            guard matches.count == 1 else { throw MacApplicationServiceError.invalidResponse }
            return matches.first
        }()
        guard let profile, profile.deletedAtMs == nil, profile.revision >= 0,
              let data = profile.parametersJSON.data(using: .utf8) else { throw MacApplicationServiceError.invalidResponse }
        return .remote(.init(parameters: try JSONDecoder().decode(ModelParameters.self, from: data), profile: profile, revision: UInt64(profile.revision)))
    }
    private nonisolated static func saveRemoteParametersOffMainActor(_ params: ModelParameters, snapshot: RemoteParameterSnapshot) throws -> RemoteParameterSnapshot {
        let p = snapshot.profile
        let input = MacCanonicalModelProfile(
            id: p.id, displayName: p.displayName, provider: p.provider, modelName: p.modelName,
            runtime: p.runtime, sourceJSON: p.sourceJSON, parametersJSON: String(decoding: try JSONEncoder().encode(params), as: UTF8.self),
            selected: false, enabled: true, revision: 0, createdAtMs: p.createdAtMs,
            updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000), deletedAtMs: nil
        )
        return .init(parameters: params, profile: input, revision: try MacApplicationPort.shared.configureModelParameters(input, expectedRevision: snapshot.revision))
    }
    #endif

    let route: AppleModelParametersRoute
    @Environment(\.dismiss) private var dismiss
    #if os(iOS)
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    #endif

    @State private var parameters: ModelParameters
    @State private var seedText: String
    @State private var savedParameters: ModelParameters
    @State private var savedSeedText: String
    @State private var numericText: [FieldKey: String] = [:]
    @State private var invalidNumericFields: Set<FieldKey> = []
    @State private var showAdvanced = false
    @State private var showsDiscardConfirmation = false
    @State private var reloadAfterDiscard = false
    @State private var saveError: String?
    @FocusState private var focusedField: FieldKey?

    #if os(macOS)
    @State private var saved = false
    @State private var isLoading = true
    @State private var isSaving = false
    @State private var loadGeneration = 0
    @State private var feedbackID = UUID()
    @State private var allowsDiscardClose = false
    @State private var localRevision: UInt64?
    @State private var remoteSnapshot: RemoteParameterSnapshot?
    @State private var selectedPreset: AppleModelParameterPreset
    #elseif os(iOS)
    @State private var editingSnapshot: ModelParametersStore.ParameterSnapshot?
    @State private var reasoningPreference: String
    @State private var reasoningEfforts: [String] = []
    @State private var initialSignature: ModelParameterDraftFingerprint?
    #endif

    init(route: AppleModelParametersRoute) {
        self.route = route
        let defaults = ModelParameters.defaults(isLocal: route.isLocal)
        _parameters = State(initialValue: defaults)
        _seedText = State(initialValue: defaults.seed.map(String.init) ?? "")
        _savedParameters = State(initialValue: defaults)
        _savedSeedText = State(initialValue: defaults.seed.map(String.init) ?? "")
        #if os(macOS)
        _selectedPreset = State(initialValue: AppleModelParameterPreset.matching(defaults))
        #elseif os(iOS)
        _reasoningPreference = State(initialValue: defaults.effectiveReasoningDisplayPreference)
        #endif
    }

    #if os(iOS)
    init(modelID: String, displayName: String, isLocal: Bool) {
        self.init(route: AppleModelParametersRoute(modelName: modelID, isLocal: isLocal, displayName: displayName))
    }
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

    private var validationMessage: String? {
        if !invalidNumericFields.isEmpty {
            return NSLocalizedString("model.parameters.invalid_values", value: "Check the displayed parameter ranges. Seed must be a whole number.", comment: "Invalid model parameters")
        }
        return AppleModelParameterValidation.message(parameters: parameters, seedText: seedText, isLocal: route.isLocal, contextRange: contextRange)
    }

    var body: some View {
        platformShell
            .task(id: route) { await loadParameters() }
            .confirmationDialog(NSLocalizedString("model.parameters.discard.title", value: "Discard parameter changes?", comment: ""), isPresented: $showsDiscardConfirmation) {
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
            } message: {
                Text(NSLocalizedString("model.parameters.discard.message", value: "Your model parameter changes have not been saved.", comment: ""))
            }
    }

    @ViewBuilder
    private var platformShell: some View {
        #if os(macOS)
        VStack(spacing: 0) {
            macHeader
            Divider().opacity(0.55)
            if let saveError {
                MacInlineNotice(title: String(localized: "Could Not Save Parameters", table: "ModelCenter"), message: saveError, kind: .failure, actionTitle: String(localized: "Reload"), action: requestReload)
                    .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.top, MacDesignTokens.Spacing.md)
                    .transition(.opacity.combined(with: .move(edge: .top)))
            } else if let validationMessage {
                MacInlineNotice(title: String(localized: "Review Parameters", table: "ModelCenter"), message: validationMessage, kind: .warning)
                    .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.top, MacDesignTokens.Spacing.md)
                    .transition(.opacity.combined(with: .move(edge: .top)))
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    limitsCard; outputCard
                    DisclosureGroup(String(localized: "Advanced", table: "ModelCenter"), isExpanded: $showAdvanced) {
                        VStack(alignment: .leading, spacing: 14) { presetCard; samplingCard; behaviorCard }.padding(.top, 8)
                    }
                    .font(.headline)
                }
                .frame(maxWidth: 720).padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.vertical, MacDesignTokens.Spacing.xl).frame(maxWidth: .infinity)
            }
            .disabled(isLoading || isSaving || !hasLoadedSnapshot)
        }
        .background(MacPageBackground())
        .background(MacEditorWindowCloseGuard(shouldPreventClose: { hasUnsavedChanges && !allowsDiscardClose }, onCloseAttempt: requestDismiss).frame(width: 0, height: 0))
        .animation(.easeInOut(duration: 0.2), value: saveError)
        .animation(.easeInOut(duration: 0.2), value: validationMessage)
        #else
        ScrollView {
            VStack(alignment: .leading, spacing: DesignTokens.spacing_lg) {
                iosHeaderCard
                if let saveError {
                    Text(saveError).font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    Button(NSLocalizedString("settings.logs.reload", value: "Reload", comment: ""), action: requestReload)
                        .accessibilityIdentifier("model-parameters-reload")
                }
                if hasLoadedSnapshot && validationMessage != nil {
                    Text(NSLocalizedString("model.parameters.invalid_values", value: "Check the displayed parameter ranges. Seed must be a whole number.", comment: ""))
                        .font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("model-parameter-validation")
                }
                Group {
                    limitsCard; outputCard
                    NolaCard {
                        DisclosureGroup(isExpanded: $showAdvanced) {
                            VStack(alignment: .leading, spacing: DesignTokens.spacing_lg) { samplingCard; behaviorCard }.padding(.top, DesignTokens.spacing_sm)
                        } label: {
                            NolaSectionTitle(icon: "slider.horizontal.3", title: NSLocalizedString("model.parameters.advanced", value: "Advanced", comment: ""))
                        }
                    }
                }.disabled(!hasLoadedSnapshot)
            }
            .padding(.horizontal, DesignTokens.spacing_lg).padding(.top, DesignTokens.spacing_lg).padding(.bottom, DesignTokens.spacing_md)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) { iosActionBar }
        .navigationTitle(L10n.format("model.parameters.navigation_title_format", route.displayTitle))
        .navigationBarTitleDisplayMode(.inline).navigationBarBackButtonHidden(true)
        .background { ChatNavigationGestureBridge(isEnabled: !hasUnsavedChanges).frame(width: 0, height: 0) }
        .interactiveDismissDisabled(hasUnsavedChanges)
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button(L10n.close, action: requestDismiss) } }
        #endif
    }

    #if os(macOS)
    private var macHeader: some View {
        HStack(spacing: 13) {
            MacIconTile(symbol: route.isLocal ? "cpu.fill" : "cloud.fill", tint: route.isLocal ? MacDesignColor.success : MacDesignColor.brand, size: MacDesignTokens.Control.featureIcon)
            VStack(alignment: .leading, spacing: 3) {
                Text(route.displayTitle).font(.system(size: 21, weight: .semibold, design: .rounded)).lineLimit(1).truncationMode(.middle).help(route.displayTitle)
                Text(route.isLocal ? String(localized: "Local MLX inference parameters", table: "ModelCenter") : String(localized: "API request parameters", table: "ModelCenter"))
                    .font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
            }
            Spacer()
            ViewThatFits(in: .horizontal) { HStack(spacing: 8) { macHeaderActions }; VStack(alignment: .trailing, spacing: 7) { macHeaderActions } }
        }
        .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.vertical, MacDesignTokens.Spacing.lg)
        .background(MacDesignColor.chrome.opacity(0.96)).animation(.easeInOut(duration: 0.18), value: saved)
    }

    @ViewBuilder
    private var macHeaderActions: some View {
        ZStack(alignment: .trailing) {
            Label(String(localized: "mac.model_parameters.saved"), systemImage: "checkmark.circle.fill").foregroundStyle(.green).opacity(saved ? 1 : 0)
            Label(String(localized: "mac.model_parameters.unsaved"), systemImage: "circle.fill").foregroundStyle(.orange).opacity(hasUnsavedChanges && !saved ? 1 : 0)
        }
        .font(.caption.weight(.medium)).fixedSize(horizontal: true, vertical: false).accessibilityHidden(!saved && !hasUnsavedChanges)
        Button(String(localized: "mac.model_parameters.reset"), action: reset).buttonStyle(MacActionButtonStyle()).disabled(isLoading || isSaving || !hasLoadedSnapshot)
        Button(String(localized: "mac.model_parameters.save"), action: save).buttonStyle(.nolaProminent).keyboardShortcut("s", modifiers: .command)
            .disabled(isLoading || isSaving || !hasUnsavedChanges || validationMessage != nil || !hasLoadedSnapshot)
        Button(String(localized: "mac.model_parameters.done"), action: requestDismiss).buttonStyle(MacActionButtonStyle()).keyboardShortcut(.cancelAction)
    }

    private var presetCard: some View {
        parameterCard(title: String(localized: "Parameter Profile", table: "ModelCenter"), symbol: "dial.medium") {
            Picker(String(localized: "Parameter Profile", table: "ModelCenter"), selection: Binding(get: { selectedPreset }, set: { preset in
                selectedPreset = preset; preset.apply(to: &parameters)
                if preset != .custom {
                    for key in [FieldKey.temperature, .topP] { numericText.removeValue(forKey: key); invalidNumericFields.remove(key) }
                }
                saved = false
            })) {
                ForEach(AppleModelParameterPreset.allCases) { Text($0.title).tag($0) }
            }
            .labelsHidden().pickerStyle(.segmented)
            Text(selectedPreset.detail).font(.caption).foregroundStyle(.secondary)
        }
    }
    #else
    private var iosHeaderCard: some View {
        NolaCard {
            NolaSectionTitle(icon: route.isLocal ? "iphone" : "cloud.fill", title: route.isLocal
                ? NSLocalizedString("model.parameters.local_title", value: "Local Model Parameters", comment: "")
                : NSLocalizedString("model.parameters.cloud_title", value: "Cloud Model Parameters", comment: ""))
            Text(route.isLocal
                ? NSLocalizedString("model.parameters.local_hint", value: "These parameters are used directly for local MLX inference; advanced options unsupported by the local engine are preserved in config.", comment: "")
                : NSLocalizedString("model.parameters.cloud_hint", value: "These parameters are included in OpenAI-compatible requests to tune stability, creativity, and output length.", comment: ""))
                .font(.subheadline).foregroundColor(.secondary)
            Text(NSLocalizedString("chat.more_settings.model_output.footer", value: "Advanced defaults are saved for the selected model and apply to every conversation using it.", comment: ""))
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var iosActionBar: some View {
        let layout = dynamicTypeSize.isAccessibilitySize ? AnyLayout(VStackLayout(spacing: DesignTokens.spacing_sm)) : AnyLayout(HStackLayout(spacing: DesignTokens.spacing_sm))
        return layout {
            Button(action: save) { Text(L10n.modelParametersSave).font(.subheadline.weight(.semibold)).frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle()) }
                .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 12))
                .disabled(!hasUnsavedChanges || validationMessage != nil || !hasLoadedSnapshot)
                .accessibilityIdentifier("model-parameters-save")
            Button(action: reset) { Text(L10n.modelParametersResetDefaults).font(.subheadline.weight(.medium)).frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle()) }
                .buttonStyle(NolaSecondaryButtonStyle(cornerRadius: 12)).disabled(!hasLoadedSnapshot)
            if focusedField != nil {
                Button { focusedField = nil } label: { Image(systemName: "keyboard.chevron.compact.down").frame(minWidth: 44, minHeight: 44).contentShape(Rectangle()) }
                    .buttonStyle(NolaSecondaryButtonStyle()).accessibilityLabel(L10n.done).accessibilityIdentifier("model-parameters-dismiss-keyboard")
            }
        }
        .frame(maxWidth: .infinity).padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, DesignTokens.spacing_sm)
        .background(DesignTokens.backgroundColor).overlay(alignment: .top) { NolaDivider() }
    }
    #endif

    // MARK: - Shared Cards & Field Builders

    private var limitsCard: some View {
        parameterCard(title: NSLocalizedString("model.parameters.limits", value: "Context & Output", comment: ""), symbol: "text.alignleft") {
            integerRow(.context, String(localized: "model.parameters.context"), $parameters.maxContextLength, contextRange, tokenUnit, "model-parameter-context")
            #if os(iOS)
            if route.isLocal {
                Label(NSLocalizedString("model.parameters.local_context_memory_hint", value: "64K is the recommended context target. Memory use also depends on model architecture and KV-cache precision; choose 0.8B for constrained devices and 4B for higher-memory devices.", comment: ""), systemImage: "memorychip")
                    .font(.caption).foregroundStyle(.secondary)
            }
            #endif
            rowDivider
            optionalIntegerRow(.compactThreshold, NSLocalizedString("model.parameters.compact_threshold", value: "Compaction Threshold", comment: ""), $parameters.compactThresholdTokens, 1_024...contextRange.upperBound, tokenUnit, NSLocalizedString("model.parameters.compact_threshold_placeholder", value: "Auto (85%)", comment: ""), "model-parameter-compact-threshold")
            rowDivider
            integerRow(.output, NSLocalizedString("model.parameters.max_output", value: "Max Output", comment: ""), $parameters.maxOutputTokens, ModelParameterLimits.outputTokens, tokenUnit, "model-parameter-output")
        }
    }

    private var samplingCard: some View {
        parameterCard(title: String(localized: "model.parameters.sampling"), symbol: "slider.horizontal.3") {
            decimalRow(.temperature, String(localized: "model.parameters.temperature"), presetTrackingBinding($parameters.temperature), 0...2, NSLocalizedString("chat.more_settings.temperature.hint", value: "Higher values are more varied; lower values are more stable.", comment: ""), "model-parameter-temperature")
            rowDivider
            decimalRow(.topP, String(localized: "model.parameters.top_p"), presetTrackingBinding($parameters.topP), 0...1, NSLocalizedString("chat.more_settings.top_p.hint", value: "Controls the cumulative probability mass of candidate tokens.", comment: ""), "model-parameter-topP")
            rowDivider
            if route.isLocal {
                integerRow(.topK, String(localized: "model.parameters.top_k"), Binding(get: { LocalSamplingSettings(parameters: parameters).topK }, set: { parameters.topK = $0 }), 1...100, candidateUnit, "model-parameter-topK")
            } else {
                optionalIntegerRow(.remoteTopK, String(localized: "model.parameters.top_k"), $parameters.topK, 1...1_000, candidateUnit, NSLocalizedString("model.parameters.optional", value: "Optional", comment: ""), "model-parameter-remote-top-k")
            }
        }
    }

    private var behaviorCard: some View {
        parameterCard(title: NSLocalizedString("model.parameters.behavior", value: "Repetition & Penalties", comment: ""), symbol: "dial.low") {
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
                TextField(String(localized: "mac.model_parameters.optional"), text: $seedText)
                    .textFieldStyle(.roundedBorder).multilineTextAlignment(.trailing).accessibilityIdentifier("model-parameter-seed")
            }
            #endif
        }
    }

    private var outputCard: some View {
        parameterCard(title: NSLocalizedString("model.parameters.output", value: "Output Controls", comment: ""), symbol: "text.bubble") {
            #if os(macOS)
            if route.isLocal {
                Label(String(localized: "Parameters apply the next time the model starts.", table: "ModelCenter"), systemImage: "power").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                rowDivider
            }
            Toggle(String(localized: "mac.model_parameters.stream"), isOn: $parameters.streamOutput).toggleStyle(.macSwitch)
            Toggle(String(localized: "mac.model_parameters.thinking"), isOn: $parameters.showThinking).toggleStyle(.macSwitch)
            rowDivider
            VStack(alignment: .leading, spacing: 7) {
                Text(String(localized: "mac.model_parameters.custom_prompt")).font(.subheadline.weight(.medium))
                TextEditor(text: $parameters.customSystemPrompt).font(.body).frame(minHeight: 92).padding(7).scrollContentBackground(.hidden)
                    .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 9))
                    .overlay { RoundedRectangle(cornerRadius: 9).stroke(Color.primary.opacity(0.08), lineWidth: 0.5) }
                    .accessibilityIdentifier("model-parameters-system-prompt")
            }
            rowDivider
            VStack(alignment: .leading, spacing: 7) {
                Text(String(localized: "mac.model_parameters.stop_sequences")).font(.subheadline.weight(.medium))
                Text(String(localized: "mac.model_parameters.stop_hint")).font(.caption).foregroundStyle(.secondary)
                TextEditor(text: $parameters.stopSequences).font(.system(.body, design: .monospaced)).frame(minHeight: 70).padding(7).scrollContentBackground(.hidden)
                    .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 9))
                    .overlay { RoundedRectangle(cornerRadius: 9).stroke(Color.primary.opacity(0.08), lineWidth: 0.5) }
            }
            #else
            Picker(NSLocalizedString("model.parameters.response_style", value: "Response Style", comment: ""), selection: $parameters.responseStyle) {
                ForEach(PromptResponseStyle.allCases) { Text($0.displayName).tag($0) }
            }.pickerStyle(.segmented)
            Text(NSLocalizedString("model.parameters.response_style.hint", value: "Only the selected response style prompt is injected into the system prompt. You can also switch it temporarily in a new chat.", comment: "")).font(.caption).foregroundColor(.secondary)
            TextEditor(text: $parameters.customSystemPrompt).accessibilityIdentifier("model-parameters-system-prompt").focused($focusedField, equals: .systemPrompt)
                .frame(minHeight: 100).font(.body).padding(DesignTokens.spacing_sm).scrollContentBackground(.hidden)
                .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1) }
            Text(NSLocalizedString("model.parameters.custom_system_prompt.hint", value: "可选：追加到内置 system prompt 后。建议写稳定的长期偏好（例如输出格式、语气、优先级）。", comment: "")).font(.caption).foregroundColor(.secondary)
            Toggle(L10n.modelParametersStreamOutput, isOn: $parameters.streamOutput)
            if !route.isLocal && !reasoningEfforts.isEmpty {
                HStack {
                    Text(ReasoningEffortPresentation.title); Spacer(minLength: 12)
                    Picker(ReasoningEffortPresentation.title, selection: $reasoningPreference) {
                        Text(ReasoningEffortPresentation.label("automatic")).tag("automatic")
                        ForEach(reasoningEfforts, id: \.self) { Text(ReasoningEffortPresentation.label($0)).tag($0) }
                        if reasoningPreference != "automatic", !reasoningEfforts.contains(reasoningPreference) {
                            Text(ReasoningEffortPresentation.label(reasoningPreference)).tag(reasoningPreference)
                        }
                    }.labelsHidden().accessibilityIdentifier("model-parameters-reasoning")
                }.frame(minHeight: 44)
            }
            Toggle(L10n.modelParametersShowThinking, isOn: $parameters.showThinking)
            Text(NSLocalizedString("model.parameters.show_thinking.hint", value: "Shows available reasoning summaries. Turning this off does not change the selected reasoning effort.", comment: "")).font(.caption).foregroundColor(.secondary)
            TextField(NSLocalizedString("model.parameters.seed.optional", value: "Seed（可选）", comment: ""), text: $seedText)
                .keyboardType(.numbersAndPunctuation).focused($focusedField, equals: .seed).nolaInputFieldSurface().textInputAutocapitalization(.never).autocorrectionDisabled()
                .accessibilityIdentifier("model-parameter-seed")
            TextField(NSLocalizedString("model.parameters.stop_sequences", value: "停止词，每行一个", comment: ""), text: $parameters.stopSequences, axis: .vertical)
                .focused($focusedField, equals: .stopSequences).lineLimit(2...5).nolaInputFieldSurface().textInputAutocapitalization(.never).autocorrectionDisabled()
            Text(NSLocalizedString("model.parameters.stop_sequences.hint", value: "停止词最多会取前 8 个；Seed 留空表示不固定随机种子。", comment: "")).font(.caption).foregroundColor(.secondary)
            #endif
        }
    }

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

    private func parameterCard<Content: View>(title: String, symbol: String, @ViewBuilder content: () -> Content) -> some View {
        #if os(macOS)
        VStack(alignment: .leading, spacing: 12) { Label(title, systemImage: symbol).font(.headline); content() }.padding(16).macPanel()
        #else
        NolaCard { NolaSectionTitle(icon: symbol, title: title); content() }
        #endif
    }

    private func integerRow(_ field: FieldKey, _ title: String, _ value: Binding<Int>, _ range: ClosedRange<Int>, _ unit: String, _ id: String) -> some View {
        numericFieldRow(field: field, title: title, detail: "\(range.lowerBound.formatted(.number))–\(range.upperBound.formatted(.number))\(unit.isEmpty ? "" : " \(unit)")", placeholder: title, text: Binding(
            get: { numericText[field] ?? String(value.wrappedValue) },
            set: { text in
                numericText[field] = text
                if let p = ModelParameterNumberParser.integer(text), range.contains(p) { value.wrappedValue = p; invalidNumericFields.remove(field) }
                else { invalidNumericFields.insert(field) }
            }
        ), allowNegative: false, decimal: false, id: id)
    }

    private func optionalIntegerRow(_ field: FieldKey, _ title: String, _ value: Binding<Int?>, _ range: ClosedRange<Int>, _ unit: String, _ placeholder: String, _ id: String) -> some View {
        numericFieldRow(field: field, title: title, detail: "\(range.lowerBound.formatted(.number))–\(range.upperBound.formatted(.number))\(unit.isEmpty ? "" : " \(unit)")", placeholder: placeholder, text: Binding(
            get: { numericText[field] ?? value.wrappedValue.map(String.init) ?? "" },
            set: { text in
                numericText[field] = text
                let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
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
            set: { text in
                numericText[field] = text
                if let p = ModelParameterNumberParser.decimal(text), range.contains(p) { value.wrappedValue = p; invalidNumericFields.remove(field) }
                else { invalidNumericFields.insert(field) }
            }
        ), allowNegative: range.lowerBound < 0, decimal: true, id: id)
    }

    private func numericFieldRow(field: FieldKey, title: String, detail: String, placeholder: String, text: Binding<String>, allowNegative: Bool, decimal: Bool, id: String) -> some View {
        let invalid = invalidNumericFields.contains(field)
        #if os(macOS)
        let danger = MacDesignColor.danger
        #else
        let danger = DesignTokens.dangerColor
        #endif
        return responsiveRow(title: title, detail: detail, invalid: invalid) {
            TextField(placeholder, text: text)
                .focused($focusedField, equals: field).foregroundStyle(invalid ? danger : Color.primary)
                .multilineTextAlignment(.trailing).monospacedDigit()
                #if os(macOS)
                .textFieldStyle(.roundedBorder)
                #else
                .keyboardType(allowNegative ? .numbersAndPunctuation : (decimal ? .decimalPad : .numberPad))
                .textInputAutocapitalization(.never).autocorrectionDisabled().nolaInputFieldSurface().frame(width: 112)
                #endif
                .accessibilityIdentifier(id)
        }
    }

    private func responsiveRow<Control: View>(title: String, detail: String, invalid: Bool = false, @ViewBuilder control: () -> Control) -> some View {
        #if os(macOS)
        let desc = VStack(alignment: .leading, spacing: 3) {
            Text(title).font(.subheadline.weight(.medium))
            Text(detail).font(.caption).foregroundStyle(invalid ? MacDesignColor.danger : .secondary).fixedSize(horizontal: false, vertical: true)
        }
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: 20) { desc; Spacer(minLength: 12); control().frame(minWidth: 110, idealWidth: 150, maxWidth: 170) }
            VStack(alignment: .leading, spacing: 10) { desc; control().frame(maxWidth: .infinity) }
        }
        #else
        let layout = dynamicTypeSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: DesignTokens.spacing_sm)) : AnyLayout(HStackLayout(spacing: DesignTokens.spacing_md))
        return VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
            layout { Text(title).font(.subheadline).foregroundStyle(.primary).frame(maxWidth: .infinity, alignment: .leading); control() }
            Text(detail).font(.caption).foregroundStyle(invalid ? DesignTokens.dangerColor : .secondary).fixedSize(horizontal: false, vertical: true)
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

    // MARK: - Persistence & Dirty Tracking

    private var hasUnsavedChanges: Bool {
        #if os(macOS)
        !numericText.isEmpty || parameters != savedParameters || seedText != savedSeedText
        #else
        initialSignature.map { currentFingerprint != $0 } ?? false
        #endif
    }

    #if os(iOS)
    private var currentFingerprint: ModelParameterDraftFingerprint {
        let topK = String(LocalSamplingSettings(parameters: parameters).topK)
        let rep = String(LocalSamplingSettings(parameters: parameters).repetitionPenalty)
        return ModelParameterDraftFingerprint(
            values: [String(parameters.maxContextLength), parameters.compactThresholdTokens.map(String.init) ?? "", String(parameters.maxOutputTokens), topK, parameters.topK.map(String.init) ?? "", String(parameters.topP), String(parameters.temperature), String(parameters.presencePenalty), String(parameters.frequencyPenalty), rep, seedText, parameters.stopSequences, reasoningPreference, String(parameters.showThinking), String(parameters.streamOutput), String(describing: parameters.responseStyle), parameters.customSystemPrompt],
            numericInput: Dictionary(uniqueKeysWithValues: numericText.map { ($0.key.rawValue, $0.value) }),
            displayedNumbers: [FieldKey.context.rawValue: String(parameters.maxContextLength), FieldKey.output.rawValue: String(parameters.maxOutputTokens), FieldKey.topK.rawValue: topK, FieldKey.topP.rawValue: String(parameters.topP), FieldKey.temperature.rawValue: String(parameters.temperature), FieldKey.presence.rawValue: String(parameters.presencePenalty), FieldKey.frequency.rawValue: String(parameters.frequencyPenalty), FieldKey.repetition.rawValue: rep]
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
        guard validationMessage == nil else { saveError = validationMessage; return }
        var normalized = parameters
        normalized.seed = Int(seedText.trimmingCharacters(in: .whitespacesAndNewlines))
        #if os(macOS)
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
                    remoteSnapshot = try await Task.detached(priority: .userInitiated) { try Self.saveRemoteParametersOffMainActor(normalized, snapshot: capRemote) }.value
                }
                parameters = normalized; savedParameters = normalized; numericText = [:]; invalidNumericFields = []
                seedText = capturedSeed; savedSeedText = capturedSeed
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
                saved = true; feedbackID = UUID(); let fid = feedbackID
                Task { try? await Task.sleep(for: .seconds(1.4)); if feedbackID == fid { saved = false } }
            } catch { saveError = error.localizedDescription }
        }
        #else
        if reasoningPreference != (editingSnapshot?.parameters.effectiveReasoningDisplayPreference ?? "automatic") {
            normalized.reasoningPreference = reasoningPreference; normalized.reasoningTier = nil
        }
        saveError = nil
        do {
            guard let editingSnapshot else { throw IOSApplicationRuntimeError.invalidResponse }
            try ModelParametersStore.shared.saveParameters(normalized, snapshot: editingSnapshot)
            container.reconfigureIfPossible(); dismiss()
        } catch { saveError = error.localizedDescription }
        #endif
    }

    @MainActor
    private func loadParameters() async {
        #if os(macOS)
        loadGeneration &+= 1; let gen = loadGeneration, route = self.route
        isLoading = true; defer { if loadGeneration == gen { isLoading = false } }
        do {
            let loaded = try await Task.detached(priority: .userInitiated) { try Self.loadSnapshotOffMainActor(route: route) }.value
            guard !Task.isCancelled, loadGeneration == gen else { return }
            let refreshed: ModelParameters
            switch loaded {
            case .local(let s): refreshed = s.parameters; localRevision = s.revision; remoteSnapshot = nil
            case .remote(let s): refreshed = s.parameters; remoteSnapshot = s; localRevision = nil
            }
            parameters = refreshed; savedParameters = refreshed; seedText = refreshed.seed.map(String.init) ?? ""; savedSeedText = seedText
            numericText = [:]; invalidNumericFields = []; selectedPreset = AppleModelParameterPreset.matching(refreshed); saveError = nil; saved = false
        } catch { if !Task.isCancelled, loadGeneration == gen { saveError = error.localizedDescription } }
        #else
        let targetID = route.modelName, store = ModelParametersStore.shared
        do {
            let loaded = try await Task.detached(priority: .userInitiated) {
                let snapshot = try store.parameterSnapshot(for: targetID)
                return (snapshot, try store.reasoningEfforts(for: snapshot))
            }.value
            guard !Task.isCancelled else { return }
            editingSnapshot = loaded.0; reasoningEfforts = loaded.1
            parameters = loaded.0.parameters; savedParameters = loaded.0.parameters
            seedText = loaded.0.parameters.seed.map(String.init) ?? ""; savedSeedText = seedText
            reasoningPreference = loaded.0.parameters.effectiveReasoningDisplayPreference
            numericText = [:]; invalidNumericFields = []; initialSignature = currentFingerprint; saveError = nil
        } catch { if !Task.isCancelled { saveError = error.localizedDescription } }
        #endif
    }
}

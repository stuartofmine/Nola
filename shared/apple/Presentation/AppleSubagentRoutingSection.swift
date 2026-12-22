// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Shared macOS & iOS collapsible "Subagent & Tiered Routing" model settings section,
//   backed by Rust Core `chat.subagent_routing`.

import Combine
import SwiftUI

#if os(macOS)
typealias MacSubagentRoutingPresentation = AppleSubagentRoutingPresentation
typealias MacSubagentRoutingSection = AppleSubagentRoutingSection
#else
typealias IOSSubagentRoutingPresentation = AppleSubagentRoutingPresentation
typealias IOSSubagentRoutingSection = AppleSubagentRoutingSection

@MainActor
private enum IOSSubagentRoutingCache {
    static var config: SubagentRoutingConfig?
}
#endif

@MainActor
final class AppleSubagentRoutingPresentation: ObservableObject {
    enum Slot {
        case defaultSubagent
        case fast
        case strong
    }

    @Published private(set) var config = SubagentRoutingConfig()
    @Published private(set) var hasLoaded = false
    @Published private(set) var isSaving = false
    @Published private(set) var error: String?

    #if os(macOS)
    let application: MacApplicationPort
    #else
    private let runtime: IOSApplicationRuntime
    #endif
    private var loadTask: Task<Void, Never>?
    private var saveTask: Task<Void, Never>?
    private var pendingSaveConfig: SubagentRoutingConfig?
    private var lastPersistedConfig = SubagentRoutingConfig()
    private var loadGeneration: UInt64 = 0
    private var saveGeneration: UInt64 = 0

    #if os(macOS)
    init(application: MacApplicationPort = .shared) {
        self.application = application
        scheduleReload()
    }
    #else
    init(runtime: IOSApplicationRuntime) {
        self.runtime = runtime
        if let cached = IOSSubagentRoutingCache.config {
            self.config = cached
            self.lastPersistedConfig = cached
            self.hasLoaded = true
        }
        scheduleReload()
    }
    #endif

    deinit {
        loadTask?.cancel()
        saveTask?.cancel()
    }

    func scheduleReload() {
        guard !isSaving, pendingSaveConfig == nil else { return }
        loadTask?.cancel()
        loadGeneration &+= 1
        let generation = loadGeneration
        let capturedSaveGeneration = saveGeneration
        #if os(macOS)
        let backend = self.application
        #else
        let backend = self.runtime
        #endif
        loadTask = Task { @MainActor [weak self] in
            await Task.yield()
            guard let self,
                  !Task.isCancelled,
                  self.loadGeneration == generation,
                  !self.isSaving,
                  self.pendingSaveConfig == nil,
                  self.saveGeneration == capturedSaveGeneration else { return }
            let result = await Task.detached(priority: .userInitiated) { () -> Result<SubagentRoutingConfig, Error> in
                Result { try backend.loadSubagentRoutingConfig() }
            }.value
            guard !Task.isCancelled,
                  self.loadGeneration == generation,
                  !self.isSaving,
                  self.pendingSaveConfig == nil,
                  self.saveGeneration == capturedSaveGeneration else { return }
            switch result {
            case .success(let loaded):
                self.lastPersistedConfig = loaded
                self.config = loaded
                self.hasLoaded = true
                self.error = nil
                #if !os(macOS)
                IOSSubagentRoutingCache.config = loaded
                #endif
            case .failure(let err):
                let prefix = NSLocalizedString(
                    "model.subagent_routing.load_failed",
                    value: "Could not load subagent routing settings.",
                    comment: "Load subagent routing settings failed"
                )
                self.error = "\(prefix) \(err.localizedDescription)"
            }
        }
    }

    func update(_ slot: Slot, to rawValue: String) {
        let normalized = SubagentRoutingConfig.normalizedSlot(rawValue)
        var next = config
        switch slot {
        case .defaultSubagent:
            guard next.defaultSubagentModel != normalized else { return }
            next.defaultSubagentModel = normalized
        case .fast:
            guard next.fastModel != normalized else { return }
            next.fastModel = normalized
        case .strong:
            guard next.strongModel != normalized else { return }
            next.strongModel = normalized
        }

        config = next
        error = nil
        isSaving = true
        loadTask?.cancel()
        saveGeneration &+= 1
        pendingSaveConfig = next

        if saveTask == nil {
            saveTask = Task { @MainActor [weak self] in
                await self?.drainSaveQueue()
            }
        }
    }

    private func drainSaveQueue() async {
        defer {
            saveTask = nil
            isSaving = false
        }
        #if os(macOS)
        let backend = self.application
        let notificationObject: Any? = backend.databaseURL
        #else
        let backend = self.runtime
        let notificationObject: Any? = nil
        #endif
        while !Task.isCancelled, let next = pendingSaveConfig {
            pendingSaveConfig = nil
            let targetGeneration = saveGeneration
            let result = await Task.detached(priority: .userInitiated) { () -> Result<SubagentRoutingConfig, Error> in
                Result {
                    _ = try backend.saveSubagentRoutingConfig(next)
                    return try backend.loadSubagentRoutingConfig()
                }
            }.value
            guard !Task.isCancelled else { return }
            switch result {
            case .success(let persisted):
                self.lastPersistedConfig = persisted
                self.hasLoaded = true
                #if !os(macOS)
                IOSSubagentRoutingCache.config = persisted
                #endif
                if self.pendingSaveConfig == nil && self.saveGeneration == targetGeneration {
                    self.config = persisted
                    self.error = nil
                }
                NotificationCenter.default.post(
                    name: .appleSubagentRoutingDidChange,
                    object: notificationObject
                )
            case .failure(let err):
                if self.pendingSaveConfig == nil && self.saveGeneration == targetGeneration {
                    self.config = self.lastPersistedConfig
                    let prefix = NSLocalizedString(
                        "model.subagent_routing.save_failed",
                        value: "Could not save subagent routing settings.",
                        comment: "Save subagent routing settings failed"
                    )
                    self.error = "\(prefix) \(err.localizedDescription)"
                }
            }
        }
    }
}

struct AppleSubagentRoutingSection: View {
    #if os(macOS)
    enum Style {
        case card
        case settingsForm
    }
    #endif

    private struct ModelChoice: Identifiable, Hashable {
        let id: String
        let title: String
    }

    #if os(macOS)
    @ObservedObject var preference: MacDefaultChatModelPresentation
    var style: Style = .card
    #else
    let models: [ModelInfo]
    #endif
    @StateObject private var routing: AppleSubagentRoutingPresentation
    @State private var isExpanded = false
    @State private var hasAppliedInitialExpansion = false
    @Environment(\.colorScheme) private var colorScheme

    #if os(macOS)
    init(
        preference: MacDefaultChatModelPresentation,
        style: Style = .card,
        routing: AppleSubagentRoutingPresentation? = nil
    ) {
        self.preference = preference
        self.style = style
        _routing = StateObject(
            wrappedValue: routing ?? AppleSubagentRoutingPresentation(application: preference.store.application)
        )
    }
    #else
    init(runtime: IOSApplicationRuntime, models: [ModelInfo]) {
        self.models = models
        let presentation = AppleSubagentRoutingPresentation(runtime: runtime)
        _routing = StateObject(wrappedValue: presentation)
        if presentation.hasLoaded {
            _hasAppliedInitialExpansion = State(initialValue: true)
            _isExpanded = State(initialValue: presentation.config.hasAnyConfiguredSlot)
        }
    }
    #endif

    private var availableChoices: [ModelChoice] {
        var seen = Set<String>()
        var choices: [ModelChoice] = []
        #if os(macOS)
        for entry in preference.catalog.entries {
            let id = entry.candidate.profileID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !id.isEmpty,
                  entry.candidate.allowedForChat,
                  entry.candidate.availability == .available,
                  seen.insert(id).inserted else { continue }
            choices.append(ModelChoice(id: id, title: entry.option.displayName))
        }
        #else
        let candidates = models
            .filter { !$0.isWebBackend }
            .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
        for model in candidates {
            let id = model.id.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !id.isEmpty, seen.insert(id).inserted else { continue }
            let label = model.source.isEmpty ? model.name : "\(model.name) · \(model.source)"
            choices.append(ModelChoice(id: id, title: label))
        }
        #endif
        return choices
    }

    private func choices(preserving currentValue: String?) -> [ModelChoice] {
        var choices = availableChoices
        if let saved = SubagentRoutingConfig.normalizedSlot(currentValue),
           !choices.contains(where: { $0.id == saved }) {
            #if os(macOS)
            let existingEntry = preference.catalog.entries.first { $0.candidate.profileID == saved }
            let label = existingEntry?.option.displayName ?? customValueLabel(for: saved)
            #else
            let label = customValueLabel(for: saved)
            #endif
            choices.append(ModelChoice(id: saved, title: label))
        }
        return choices
    }

    private func customValueLabel(for saved: String) -> String {
        String(
            format: NSLocalizedString(
                "model.subagent_routing.custom_value_format",
                value: "%@ (Custom)",
                comment: "Custom saved model identifier in subagent routing picker"
            ),
            saved
        )
    }

    private var titleText: String {
        NSLocalizedString(
            "model.subagent_routing.title",
            value: "Subagent & Tiered Routing",
            comment: "Subagent and tiered routing settings section title"
        )
    }

    private var subtitleText: String {
        NSLocalizedString(
            "model.subagent_routing.subtitle",
            value: "Route subagents and fast/strong tiers to dedicated models. Leave on Auto to inherit the active conversation model.",
            comment: "Subagent and tiered routing settings description"
        )
    }

    private var autoOptionText: String {
        NSLocalizedString(
            "model.subagent_routing.auto_inherit",
            value: "Auto (Inherit current conversation model)",
            comment: "Auto inherit current conversation model option"
        )
    }

    private var defaultSlotTitleText: String {
        NSLocalizedString(
            "model.subagent_routing.default_subagent",
            value: "Default Subagent Model",
            comment: "Default subagent model picker label"
        )
    }

    private var fastSlotTitleText: String {
        NSLocalizedString(
            "model.subagent_routing.fast_model",
            value: "Fast Model",
            comment: "Fast tier model picker label"
        )
    }

    private var strongSlotTitleText: String {
        NSLocalizedString(
            "model.subagent_routing.strong_model",
            value: "Strong Model",
            comment: "Strong tier model picker label"
        )
    }

    private var defaultSlotHintText: String {
        NSLocalizedString(
            "model.subagent_routing.default_subagent_hint",
            value: "Used by ad-hoc subagents when no explicit model or tier is specified.",
            comment: "Default subagent model picker hint"
        )
    }

    private var fastSlotHintText: String {
        NSLocalizedString(
            "model.subagent_routing.fast_model_hint",
            value: "Used for lightweight, fast-tier subagent tasks.",
            comment: "Fast tier model picker hint"
        )
    }

    private var strongSlotHintText: String {
        NSLocalizedString(
            "model.subagent_routing.strong_model_hint",
            value: "Used for complex, strong-tier reasoning and verification tasks.",
            comment: "Strong tier model picker hint"
        )
    }

    private var configuredCountText: String {
        String(
            format: NSLocalizedString(
                "model.subagent_routing.configured_count_format",
                value: "%d configured",
                comment: "Count of configured subagent routing slots"
            ),
            routing.config.configuredSlotCount
        )
    }

    private var retryText: String {
        NSLocalizedString(
            "model.subagent_routing.retry",
            value: "Retry",
            comment: "Retry loading subagent routing settings"
        )
    }

    private func slotBinding(
        value: String?,
        slot: AppleSubagentRoutingPresentation.Slot
    ) -> Binding<String> {
        Binding(
            get: { value ?? "" },
            set: { newValue in
                routing.update(slot, to: newValue)
            }
        )
    }

    #if os(macOS)
    var body: some View {
        Group {
            switch style {
            case .card:
                cardBody
            case .settingsForm:
                settingsFormBody
            }
        }
        .onChange(of: routing.hasLoaded) { _, loaded in
            guard loaded, !hasAppliedInitialExpansion else { return }
            hasAppliedInitialExpansion = true
            if routing.config.hasAnyConfiguredSlot {
                isExpanded = true
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .appleSubagentRoutingDidChange)) { notification in
            if let url = notification.object as? URL, url != routing.application.databaseURL { return }
            routing.scheduleReload()
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            routing.scheduleReload()
        }
    }

    private var cardBody: some View {
        DisclosureGroup(isExpanded: $isExpanded) {
            VStack(alignment: .leading, spacing: 12) {
                Text(subtitleText)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                errorBanner
                VStack(alignment: .leading, spacing: 10) {
                    slotPickerRow(
                        title: defaultSlotTitleText,
                        hint: defaultSlotHintText,
                        value: routing.config.defaultSubagentModel,
                        slot: .defaultSubagent,
                        accessibilityID: "mac-subagent-routing-default-picker"
                    )
                    slotPickerRow(
                        title: fastSlotTitleText,
                        hint: fastSlotHintText,
                        value: routing.config.fastModel,
                        slot: .fast,
                        accessibilityID: "mac-subagent-routing-fast-picker"
                    )
                    slotPickerRow(
                        title: strongSlotTitleText,
                        hint: strongSlotHintText,
                        value: routing.config.strongModel,
                        slot: .strong,
                        accessibilityID: "mac-subagent-routing-strong-picker"
                    )
                }
            }
            .padding(.horizontal, MacRowDisclosureStyle.plainInset)
            .padding(.top, 6)
        } label: {
            headerLabel
        }
        .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac-subagent-routing-toggle", isPlain: true))
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(
            MacDesignColor.panel,
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
        .accessibilityIdentifier("mac-subagent-routing-card")
    }

    private var settingsFormBody: some View {
        Section {
            DisclosureGroup(isExpanded: $isExpanded) {
                Text(subtitleText)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                errorBanner
                formPicker(
                    title: defaultSlotTitleText,
                    hint: defaultSlotHintText,
                    value: routing.config.defaultSubagentModel,
                    slot: .defaultSubagent,
                    accessibilityID: "settings-subagent-routing-default-picker"
                )
                formPicker(
                    title: fastSlotTitleText,
                    hint: fastSlotHintText,
                    value: routing.config.fastModel,
                    slot: .fast,
                    accessibilityID: "settings-subagent-routing-fast-picker"
                )
                formPicker(
                    title: strongSlotTitleText,
                    hint: strongSlotHintText,
                    value: routing.config.strongModel,
                    slot: .strong,
                    accessibilityID: "settings-subagent-routing-strong-picker"
                )
            } label: {
                headerLabel
            }
            .accessibilityIdentifier("settings-subagent-routing-disclosure")
        }
    }

    private var headerLabel: some View {
        HStack(spacing: 8) {
            Image(systemName: "arrow.triangle.branch")
                .font(.system(size: 12.5, weight: .semibold))
                .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.88) : Color.primary)
            Text(titleText)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(colorScheme == .dark ? Color.white : Color.primary)
            if routing.config.hasAnyConfiguredSlot {
                Text(configuredCountText)
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.84) : Color.primary.opacity(0.75))
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(MacDesignColor.surfaceRaised, in: Capsule())
                    .overlay(
                        Capsule()
                            .strokeBorder(MacDesignColor.hairline, lineWidth: 0.5)
                    )
            }
            if routing.isSaving {
                ProgressView()
                    .controlSize(.small)
            }
        }
    }

    @ViewBuilder
    private var errorBanner: some View {
        if let error = routing.error {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .foregroundStyle(MacDesignColor.danger)
                Text(error)
                    .font(.caption)
                    .foregroundStyle(MacDesignColor.danger)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                Button(retryText) {
                    routing.scheduleReload()
                }
                .buttonStyle(MacActionButtonStyle())
                .controlSize(.small)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(
                MacDesignColor.danger.opacity(colorScheme == .dark ? 0.18 : 0.10),
                in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.control, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: MacDesignTokens.Radius.control, style: .continuous)
                    .strokeBorder(MacDesignColor.danger.opacity(0.28), lineWidth: 1)
            }
            .accessibilityIdentifier("mac-subagent-routing-error")
        }
    }

    private func slotPickerRow(
        title: String,
        hint: String,
        value: String?,
        slot: AppleSubagentRoutingPresentation.Slot,
        accessibilityID: String
    ) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 12) {
                Text(title)
                    .font(.callout.weight(.medium))
                    .foregroundStyle(.primary)
                    .frame(minWidth: 165, alignment: .leading)
                Spacer(minLength: 8)
                Picker(title, selection: slotBinding(value: value, slot: slot)) {
                    Text(autoOptionText).tag("")
                    ForEach(choices(preserving: value)) { choice in
                        Text(choice.title).tag(choice.id)
                    }
                }
                .labelsHidden()
                .pickerStyle(.menu)
                .frame(maxWidth: 320, alignment: .trailing)
                .accessibilityIdentifier(accessibilityID)
            }
            Text(hint)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func formPicker(
        title: String,
        hint: String,
        value: String?,
        slot: AppleSubagentRoutingPresentation.Slot,
        accessibilityID: String
    ) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Picker(title, selection: slotBinding(value: value, slot: slot)) {
                Text(autoOptionText).tag("")
                ForEach(choices(preserving: value)) { choice in
                    Text(choice.title).tag(choice.id)
                }
            }
            .accessibilityIdentifier(accessibilityID)
            Text(hint)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
    #else
    var body: some View {
        NolaCard {
            DisclosureGroup(isExpanded: $isExpanded) {
                VStack(alignment: .leading, spacing: 12) {
                    Text(subtitleText)
                        .font(.footnote)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .fixedSize(horizontal: false, vertical: true)

                    if let error = routing.error {
                        errorBanner(error)
                    }

                    VStack(alignment: .leading, spacing: 10) {
                        slotRow(
                            title: defaultSlotTitleText,
                            hint: defaultSlotHintText,
                            value: routing.config.defaultSubagentModel,
                            slot: .defaultSubagent,
                            accessibilityID: "ios-subagent-routing-default-picker"
                        )
                        NolaDivider()
                        slotRow(
                            title: fastSlotTitleText,
                            hint: fastSlotHintText,
                            value: routing.config.fastModel,
                            slot: .fast,
                            accessibilityID: "ios-subagent-routing-fast-picker"
                        )
                        NolaDivider()
                        slotRow(
                            title: strongSlotTitleText,
                            hint: strongSlotHintText,
                            value: routing.config.strongModel,
                            slot: .strong,
                            accessibilityID: "ios-subagent-routing-strong-picker"
                        )
                    }
                }
                .padding(.top, 4)
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.triangle.branch")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                    Text(titleText)
                        .font(.headline)
                        .foregroundStyle(DesignTokens.contentColor)
                        .lineLimit(1)
                        .minimumScaleFactor(0.85)
                    if routing.config.hasAnyConfiguredSlot {
                        Text(configuredCountText)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .lineLimit(1)
                            .fixedSize()
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(DesignTokens.choiceFillColor, in: Capsule())
                            .overlay(
                                Capsule()
                                    .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.5)
                            )
                    }
                    if routing.isSaving {
                        ProgressView()
                            .controlSize(.small)
                    }
                }
                .frame(minHeight: 44)
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
            .accessibilityIdentifier("ios-subagent-routing-disclosure")
        }
        .accessibilityIdentifier("ios-subagent-routing-card")
        .onChange(of: routing.hasLoaded) { _, loaded in
            guard loaded, !hasAppliedInitialExpansion else { return }
            hasAppliedInitialExpansion = true
            if routing.config.hasAnyConfiguredSlot {
                isExpanded = true
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .appleSubagentRoutingDidChange)) { _ in
            routing.scheduleReload()
        }
    }

    private func errorBanner(_ message: String) -> some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(DesignTokens.dangerColor)
            Text(message)
                .font(.footnote)
                .foregroundStyle(DesignTokens.dangerColor)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 6)
            Button(retryText) {
                routing.scheduleReload()
            }
            .font(.footnote.weight(.semibold))
            .buttonStyle(.bordered)
            .controlSize(.small)
        }
        .padding(10)
        .background(
            DesignTokens.dangerColor.opacity(colorScheme == .dark ? 0.18 : 0.10),
            in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous)
        )
        .accessibilityIdentifier("ios-subagent-routing-error")
    }

    private func slotRow(
        title: String,
        hint: String,
        value: String?,
        slot: AppleSubagentRoutingPresentation.Slot,
        accessibilityID: String
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(DesignTokens.contentColor)
            Picker(title, selection: slotBinding(value: value, slot: slot)) {
                Text(autoOptionText).tag("")
                ForEach(choices(preserving: value)) { choice in
                    Text(choice.title).tag(choice.id)
                }
            }
            .labelsHidden()
            .pickerStyle(.menu)
            .tint(DesignTokens.actionColor)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .padding(.horizontal, 12)
            .background(
                DesignTokens.choiceFillColor,
                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.5)
            )
            .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .accessibilityIdentifier(accessibilityID)
            Text(hint)
                .font(.caption)
                .foregroundStyle(DesignTokens.secondaryContentColor)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
    #endif
}

// SPDX-License-Identifier: AGPL-3.0-only
// Shared Expert Directory, Editor Form Controls, Validation, and Room Helpers for macOS & iOS.

import SwiftUI

nonisolated struct AppleExpertModelOption: Identifiable, Equatable, Sendable {
    let id: String
    let displayName: String
}

nonisolated enum AppleExpertDirectoryFilter {
    static func filterRoles(_ roles: [AppleExpertRoleTemplate], query: String, locale: Locale) -> [AppleExpertRoleTemplate] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return roles }
        return roles.filter {
            $0.localizedName(locale: locale).localizedCaseInsensitiveContains(needle)
                || $0.localizedDescription(locale: locale).localizedCaseInsensitiveContains(needle)
        }
    }

    static func filterAgents(_ agents: [ApplePersistentAgent<AppleCoreJSONValue>], query: String) -> [ApplePersistentAgent<AppleCoreJSONValue>] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return agents }
        return agents.filter { $0.name.localizedCaseInsensitiveContains(needle) || $0.description.localizedCaseInsensitiveContains(needle) }
    }
}

nonisolated enum AppleExpertEditorValidationError: LocalizedError {
    case rejected(String)
    var errorDescription: String? { switch self { case .rejected(let message): return message } }
}

nonisolated enum AppleExpertEditorValidator {
    static func validateAndApply(
        configuration: AppleExpertConfigurationDraft,
        originalDefaults: AppleCoreJSONValue,
        availableModelIDs: Set<String>,
        supportsExpertReasoning: Bool,
        supportedReasoningEfforts: () throws -> [String],
        isReadableTemplate: (String) throws -> Bool,
        removingModelOverrides: Set<String> = [],
        unavailableModelMessage: String,
        unavailableTemplateMessage: String,
        unsupportedReasoningMessage: String,
        unavailableReasoningMessage: String
    ) throws -> AppleCoreJSONValue {
        let previous = try AppleExpertConfigurationDraft(defaults: originalDefaults)
        if configuration.modelID != previous.modelID, !configuration.modelID.isEmpty, !availableModelIDs.contains(configuration.modelID) {
            throw AppleExpertEditorValidationError.rejected(unavailableModelMessage)
        }
        if configuration.templateID != previous.templateID, !configuration.templateID.isEmpty, !(try isReadableTemplate(configuration.templateID)) {
            throw AppleExpertEditorValidationError.rejected(unavailableTemplateMessage)
        }
        if configuration.reasoningEffort != previous.reasoningEffort, !supportsExpertReasoning {
            throw AppleExpertEditorValidationError.rejected(unsupportedReasoningMessage)
        }
        if configuration.reasoningEffort != "automatic",
           configuration.reasoningEffort != previous.reasoningEffort || configuration.modelID != previous.modelID {
            guard supportsExpertReasoning else { throw AppleExpertEditorValidationError.rejected(unsupportedReasoningMessage) }
            guard try supportedReasoningEfforts().contains(configuration.reasoningEffort) else {
                throw AppleExpertEditorValidationError.rejected(unavailableReasoningMessage)
            }
        }
        return try configuration.applying(to: originalDefaults, removingModelOverrides: removingModelOverrides)
    }
}

struct AppleBadgeFlowLayout: Layout {
    var spacing: CGFloat = 6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(maxWidth: proposal.width ?? .infinity, subviews: subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (index, frame) in arrange(maxWidth: bounds.width, subviews: subviews).frames.enumerated() {
            // Place with the same width we measured. A long label would
            // otherwise expand to its unwrapped size and overlap the next row.
            subviews[index].place(
                at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY),
                proposal: ProposedViewSize(frame.size)
            )
        }
    }

    private func arrange(maxWidth: CGFloat, subviews: Subviews) -> (size: CGSize, frames: [CGRect]) {
        var frames: [CGRect] = []
        var x: CGFloat = 0, y: CGFloat = 0, rowHeight: CGFloat = 0, usedWidth: CGFloat = 0
        for subview in subviews {
            var size = subview.sizeThatFits(.unspecified)
            if size.width > maxWidth, maxWidth.isFinite { size = subview.sizeThatFits(ProposedViewSize(width: maxWidth, height: nil)) }
            if x > 0, x + size.width > maxWidth { x = 0; y += rowHeight + spacing; rowHeight = 0 }
            frames.append(CGRect(x: x, y: y, width: size.width, height: size.height))
            x += size.width + spacing; rowHeight = max(rowHeight, size.height); usedWidth = max(usedWidth, x - spacing)
        }
        return (CGSize(width: usedWidth, height: y + rowHeight), frames)
    }
}

struct AppleExpertDirectorySearchBar: View {
    @Binding var query: String
    let placeholder: String
    let clearLabel: String
    var searchIdentifier: String? = nil
    var clearIdentifier: String? = nil
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        HStack(spacing: 8) {
            #if os(macOS)
            Image(systemName: "magnifyingglass").font(.system(size: 11)).foregroundStyle(.secondary)
            TextField(
                placeholder,
                text: $query,
                prompt: Text(placeholder).foregroundColor(colorScheme == .dark ? Color.white.opacity(0.45) : Color.secondary)
            )
            .textFieldStyle(.plain)
            .font(.system(size: 12.5))
            .accessibilityLabel(placeholder)
            .accessibilityIdentifier(searchIdentifier ?? "")
            #else
            Image(systemName: "magnifyingglass").font(.subheadline).foregroundStyle(.secondary)
            TextField(placeholder, text: $query).textInputAutocapitalization(.never).autocorrectionDisabled().font(.subheadline)
                .accessibilityIdentifier(searchIdentifier ?? "")
            #endif
            if !query.isEmpty {
                Button { query = "" } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                        #if os(macOS)
                        .frame(width: 28, height: 28)
                        #else
                        .frame(minWidth: 44, minHeight: 44)
                        #endif
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain).accessibilityLabel(clearLabel).accessibilityIdentifier(clearIdentifier ?? "")
            }
        }
        #if os(macOS)
        .padding(.horizontal, 12).frame(height: 32)
        .background(Color.primary.opacity(0.05), in: Capsule(style: .continuous))
        .overlay(Capsule(style: .continuous).strokeBorder(Color.primary.opacity(0.10), lineWidth: 1))
        #else
        .padding(.leading, 14).frame(minHeight: 44)
        .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
        #endif
    }
}

struct AppleExpertLiveIdentityBanner: View {
    let name: String
    let descriptionText: String
    let fallbackTitle: String
    let fallbackDescription: String
    @Binding var bubbleColor: AppleExpertBubbleColor
    var showsColorPicker: Bool = false
    var colorPickerTitle: String = ""
    var showsCardChrome: Bool = true
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let titleText = name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? fallbackTitle : name.trimmingCharacters(in: .whitespacesAndNewlines)
        let descText = descriptionText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? fallbackDescription : descriptionText.trimmingCharacters(in: .whitespacesAndNewlines)
        #if os(macOS)
        let avatarRadius: CGFloat = 22
        #else
        let avatarRadius: CGFloat = 14
        #endif
        VStack(alignment: .leading, spacing: 14) {
            let accent = bubbleColor.accent(colorScheme)
            let headerRow = HStack(alignment: .center, spacing: 12) {
                Text(String(titleText.prefix(1)).uppercased())
                    .font(.system(size: 18, weight: .semibold, design: .rounded))
                    .foregroundStyle(accent)
                    .frame(width: 44, height: 44)
                    .background(accent.opacity(colorScheme == .dark ? 0.20 : 0.14), in: RoundedRectangle(cornerRadius: avatarRadius, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: avatarRadius, style: .continuous).strokeBorder(accent.opacity(colorScheme == .dark ? 0.42 : 0.28), lineWidth: 1))
                VStack(alignment: .leading, spacing: 3) {
                    Text(titleText).font(.system(size: 15, weight: .semibold)).foregroundStyle(.primary).lineLimit(1)
                    Text(descText).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                }
                Spacer(minLength: 0)
            }
            if showsCardChrome {
                headerRow
                    .padding(14).frame(maxWidth: .infinity, alignment: .leading)
                    .background(bubbleColor.fill(colorScheme), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(accent.opacity(0.24), lineWidth: 1))
            } else {
                headerRow
                    .padding(.vertical, 2)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }

            if showsColorPicker {
                VStack(alignment: .leading, spacing: 6) {
                    if !colorPickerTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text(colorPickerTitle).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                    }
                    AppleBadgeFlowLayout(spacing: 4) {
                        ForEach(AppleExpertBubbleColor.allCases) { swatch in
                            let isSelected = bubbleColor == swatch
                            let swatchAccent = swatch.accent(colorScheme)
                            Button { bubbleColor = swatch } label: {
                                Circle()
                                    .fill(swatchAccent.opacity(colorScheme == .dark ? 0.85 : 0.88))
                                    .frame(width: 24, height: 24)
                                    .overlay(
                                        Circle().strokeBorder(Color.white.opacity(colorScheme == .dark ? 0.25 : 0.45), lineWidth: 0.75)
                                    )
                                    .padding(3)
                                    .overlay(
                                        Circle().stroke(isSelected ? swatchAccent : Color.clear, lineWidth: 2)
                                    )
                                    .overlay {
                                        if isSelected {
                                            Image(systemName: "checkmark")
                                                .font(.system(size: 10, weight: .bold))
                                                .foregroundStyle(Color.white)
                                        }
                                    }
                                    .frame(width: 34, height: 34)
                                    .contentShape(Circle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(Text(LocalizedStringKey(swatch.localizationKey)))
                            .accessibilityIdentifier("experts.color." + swatch.rawValue)
                        }
                    }
                }
            }
        }
    }
}

struct AppleExpertModelPicker: View {
    @Binding var selectedModelID: String
    let options: [AppleExpertModelOption]
    let title: LocalizedStringKey
    let defaultLabel: LocalizedStringKey
    let unavailableLabel: (String) -> String
    let accessibilityIdentifier: String
    var onModelChange: (() -> Void)? = nil

    var body: some View {
        Picker(title, selection: $selectedModelID) {
            Text(defaultLabel).tag("")
            ForEach(options) { Text($0.displayName).tag($0.id) }
            if !selectedModelID.isEmpty, !options.contains(where: { $0.id == selectedModelID }) {
                Text(unavailableLabel(selectedModelID)).tag(selectedModelID)
            }
        }
        .accessibilityIdentifier(accessibilityIdentifier)
        .onChange(of: selectedModelID) { _, _ in onModelChange?() }
    }
}

struct AppleExpertReasoningPicker: View {
    @Binding var reasoningEffort: String
    let efforts: [String]
    let supportsExpertReasoning: Bool
    let title: String
    let automaticLabel: String
    let effortLabel: (String) -> String
    let unavailableLabel: (String) -> String
    let emptyCaption: String
    var unsupportedCaption: String? = nil
    let accessibilityIdentifier: String

    var body: some View {
        if supportsExpertReasoning || unsupportedCaption == nil {
            Picker(title, selection: $reasoningEffort) {
                Text(automaticLabel).tag("automatic")
                ForEach(efforts, id: \.self) { Text(effortLabel($0)).tag($0) }
                if reasoningEffort != "automatic", !efforts.contains(reasoningEffort) {
                    Text(unavailableLabel(reasoningEffort)).tag(reasoningEffort).disabled(true)
                }
            }
            .accessibilityIdentifier(accessibilityIdentifier).disabled(!supportsExpertReasoning)
            if efforts.isEmpty { Text(emptyCaption).font(.caption).foregroundStyle(.secondary) }
        } else if let unsupportedCaption {
            Text(unsupportedCaption).font(.footnote).foregroundStyle(.secondary)
        }
    }
}

struct AppleExpertEditablePromptEditor: View {
    @Binding var prompt: String
    let title: String
    let placeholder: String?
    let resetLabel: String
    let rolePrompt: String?
    let accessibilityIdentifier: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(title).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                Spacer()
                if let rolePrompt, prompt != rolePrompt {
                    Button(resetLabel) { prompt = rolePrompt }.font(.caption.weight(.medium)).buttonStyle(.plain).foregroundStyle(Color.accentColor)
                }
            }
            ZStack(alignment: .topLeading) {
                if let placeholder, prompt.isEmpty {
                    Text(placeholder).font(.callout).foregroundStyle(.tertiary).padding(.top, 8).padding(.leading, 4)
                }
                TextEditor(text: $prompt)
                    #if os(macOS)
                    .font(.system(size: 12.5)).frame(minHeight: 110, maxHeight: 200)
                    #else
                    .font(.callout).frame(minHeight: 112, maxHeight: 220).scrollContentBackground(.hidden)
                    #endif
                    .accessibilityIdentifier(accessibilityIdentifier)
            }
            .padding(10)
            .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.75))
        }
    }
}

struct AppleExpertToolSuitePicker: View {
    @Binding var allowedTools: [String]
    let roleTools: [String]
    let allDefaultSummary: String
    let selectedSummary: (Int) -> String
    let resetAllLabel: String
    let loadRoleToolsLabel: String
    let hintText: String
    let displayTitle: (AppleExpertToolOption) -> String
    let identifierPrefix: String
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let options = AppleExpertToolCatalog.mergedOptions(including: roleTools + allowedTools)
        #if os(macOS)
        let minCol: CGFloat = 136
        #else
        let minCol: CGFloat = 118
        #endif
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(allowedTools.isEmpty ? allDefaultSummary : selectedSummary(allowedTools.count))
                    .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                Spacer()
                if !allowedTools.isEmpty {
                    Button(resetAllLabel) { allowedTools = [] }.font(.caption.weight(.medium)).buttonStyle(.plain).foregroundStyle(Color.accentColor)
                } else if !roleTools.isEmpty {
                    Button(loadRoleToolsLabel) { allowedTools = roleTools }.font(.caption.weight(.medium)).buttonStyle(.plain).foregroundStyle(Color.accentColor)
                }
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: minCol), alignment: .leading)], alignment: .leading, spacing: 6) {
                ForEach(options) { item in
                    let isSelected = allowedTools.contains(item.id)
                    Button {
                        if let i = allowedTools.firstIndex(of: item.id) { allowedTools.remove(at: i) } else { allowedTools.append(item.id) }
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: isSelected ? "checkmark.circle.fill" : item.systemImage).font(.system(size: 11, weight: .semibold))
                            Text(displayTitle(item)).font(.caption.weight(isSelected ? .semibold : .regular)).lineLimit(1)
                        }
                        .foregroundStyle(isSelected ? Color.white : Color.primary)
                        .padding(.horizontal, 11).padding(.vertical, 7).frame(maxWidth: .infinity, alignment: .leading)
                        .background(isSelected ? Color.accentColor : Color.primary.opacity(colorScheme == .dark ? 0.08 : 0.05), in: Capsule(style: .continuous))
                        .overlay(Capsule(style: .continuous).strokeBorder(isSelected ? Color.clear : Color.primary.opacity(0.10), lineWidth: 1))
                    }
                    .buttonStyle(.plain).accessibilityIdentifier(identifierPrefix + item.id)
                }
            }
            Text(hintText).font(.caption).foregroundStyle(.secondary)
        }
    }
}

struct AppleExpertRoleToolsGrid: View {
    let tools: [String]
    let displayTitle: (String) -> String

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 124), alignment: .leading)], alignment: .leading, spacing: 6) {
            ForEach(tools, id: \.self) { tool in
                Text(displayTitle(tool)).font(.caption.weight(.medium)).foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 11).padding(.vertical, 5).frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.primary.opacity(0.05), in: Capsule(style: .continuous))
                    .overlay(Capsule(style: .continuous).strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.75))
            }
        }
    }
}

struct AppleResumableExpertMessageCard: View {
    let previewText: String
    let errorMessage: String?
    let isResuming: Bool
    let resumeIdentifier: String?
    let onResume: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(LocalizedStringKey("room.pending_expert_message")).font(.caption).foregroundStyle(.secondary)
            Text(previewText).font(.callout).lineLimit(3)
            if let errorMessage { Text(errorMessage).font(.caption).foregroundStyle(.red) }
            Button(LocalizedStringKey("room.resume_complete_experts"), action: onResume)
                #if os(iOS)
                .frame(minHeight: 44)
                #endif
                .disabled(isResuming).accessibilityIdentifier(resumeIdentifier ?? "")
        }
    }
}

/// Shared sender avatar + name column rendered beside expert replies on macOS and iOS.
struct AppleExpertIdentityColumn: View {
    let name: String
    let avatarSize: CGFloat
    let columnWidth: CGFloat
    let showsSender: Bool
    var topPadding: CGFloat = 0
    var nameIdentifier: String? = nil

    var body: some View {
        VStack(spacing: 6) {
            AppleExpertAvatar(name: name, size: avatarSize)
            AppleExpertName(name: name, alignment: .center)
                .accessibilityIdentifier(nameIdentifier ?? "")
        }
        .frame(width: columnWidth)
        .padding(.top, topPadding)
        .opacity(showsSender ? 1 : 0)
        .accessibilityHidden(!showsSender)
    }
}

/// Shared subagent-callable toggle used by both macOS and iOS expert editors.
struct AppleExpertSubagentToggle: View {
    @Binding var isOn: Bool
    let title: String
    let caption: String
    let accessibilityIdentifier: String

    var body: some View {
        Toggle(isOn: $isOn) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    #if os(iOS)
                    .font(.subheadline.weight(.medium))
                    #endif
                Text(caption)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .accessibilityIdentifier(accessibilityIdentifier)
    }
}

/// Shared draft dirty-check & role application logic for macOS & iOS expert editors.
nonisolated enum AppleExpertDraftHelpers {
    static func applyRole(
        _ role: AppleExpertRoleTemplate,
        locale: Locale,
        configuration: inout AppleExpertConfigurationDraft,
        name: inout String,
        description: inout String,
        forceMetadata: Bool = false
    ) {
        configuration.templateID = role.id
        configuration.systemPrompt = role.prompt
        configuration.allowedTools = role.toolPack.tools
        if forceMetadata || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            name = role.localizedName(locale: locale)
        }
        if forceMetadata || description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            description = role.localizedDescription(locale: locale)
        }
    }

    static func isEditorDirty(
        name: String,
        description: String,
        configuration: AppleExpertConfigurationDraft,
        bubbleColor: AppleExpertBubbleColor,
        savedBubbleColor: AppleExpertBubbleColor,
        original: ApplePersistentAgent<AppleCoreJSONValue>?,
        isEnabled: Bool? = nil,
        hasRemovedModelOverrides: Bool = false
    ) -> Bool {
        guard let originalDraft = try? AppleExpertConfigurationDraft(defaults: original?.defaults ?? .object([:])) else {
            return true
        }
        let enabledChanged = isEnabled.map { $0 != (original?.availability == "active" || original == nil) } ?? false
        return name != (original?.name ?? "")
            || description != (original?.description ?? "")
            || enabledChanged
            || configuration != originalDraft
            || hasRemovedModelOverrides
            || bubbleColor != savedBubbleColor
    }
}

/// Preserve canonical source order even with missing/skewed wall clocks.
nonisolated enum AppleExpertTimelineOrder {
    static func attach<Item>(
        ordinary: [Item],
        replies: [Item],
        ordinaryID: (Item) -> String?,
        parentID: (Item) -> String?
    ) -> [Item] {
        var consumed = Set<Int>()
        var result: [Item] = []
        for item in ordinary {
            result.append(item)
            guard let id = ordinaryID(item) else { continue }
            for (index, reply) in replies.enumerated() where !consumed.contains(index) {
                guard let parent = parentID(reply), parent == id ||
                    (UUID(uuidString: parent) != nil && UUID(uuidString: parent) == UUID(uuidString: id)) else { continue }
                result.append(reply)
                consumed.insert(index)
            }
        }
        result.append(contentsOf: replies.enumerated().filter { !consumed.contains($0.offset) }.map(\.element))
        return result
    }
}

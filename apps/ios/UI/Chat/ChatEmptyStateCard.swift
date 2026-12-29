// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements ChatEmptyStateCard logic in the iOS UI layer.
// - Interfaces:
//   - ChatEmptyStateCard
// - APIs:
//   - none
//
import SwiftUI

struct ChatEmptyStateCard: View {
    let modelChoices: ChatModelChoices
    let modelNotice: String?
    private var selectedModel: ModelInfo? { modelChoices.selectedModel }
    let hybridDeviceToolsEnabled: Bool
    let hostConnectionPhase: ChatHostConnectionPhase
    let onSuggestion: (String) -> Void
    let onPrimaryAction: () -> Void
    let onOpenHost: (() -> Void)?
    let loadingModels: Bool
    let modelCatalogFailed: Bool
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.dynamicTypeSize) private var typeSize

    private struct SuggestionItem: Identifiable {
        let id: String
        let symbol: String
        let title: String
        let prompt: String
    }

    private var suggestions: [SuggestionItem] {
        [
            SuggestionItem(
                id: "schedule",
                symbol: "calendar.badge.clock",
                title: NSLocalizedString("chat.suggest.schedule.title", value: "Plan and execute", comment: "Plan today title"),
                prompt: NSLocalizedString("chat.suggest.schedule", value: "Plan today around my schedule and priorities", comment: "Plan today from priorities")
            ),
            SuggestionItem(
                id: "signals",
                symbol: "waveform.path.ecg",
                title: NSLocalizedString("chat.suggest.signals.title", value: "Review recent updates", comment: "Review recent signals title"),
                prompt: NSLocalizedString("chat.suggest.brainstorm", value: "Summarize important changes in my recent data", comment: "Review recent personal signals")
            ),
            SuggestionItem(
                id: "document",
                symbol: "doc.text",
                title: NSLocalizedString("chat.suggest.document.title", value: "Work with a document", comment: "Work with document title"),
                prompt: NSLocalizedString("chat.suggest.translate", value: "Analyze an uploaded file and highlight key facts and impact", comment: "Analyze an uploaded file")
            ),
        ]
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            if loadingModels {
                ProgressView().frame(maxWidth: .infinity)
            } else if modelCatalogFailed {
                Label("chat.setup.readFailed", systemImage: "exclamationmark.circle")
                    .font(.body).fixedSize(horizontal: false, vertical: true)
                Button("common.retry", action: onPrimaryAction)
                    .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill))
            } else if !modelChoices.hasModels && selectedModel == nil {
                Text("chat.setup.title")
                    .font(.title2.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                if let modelNotice { noticeText(modelNotice) }
                VStack(spacing: 0) {
                    setupOption("chat.setup.add", description: "chat.setup.addBody", icon: "plus",
                                identifier: "chat.configureModel", action: onPrimaryAction)
                    if let onOpenHost {
                        Divider().padding(.horizontal, DesignTokens.spacing_lg)
                        setupOption("chat.setup.host", description: "chat.setup.hostBody", icon: "desktopcomputer",
                                    identifier: "chat.connectHost", action: onOpenHost)
                    }
                }
                .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    Text("chat.empty.greeting")
                        .font(.title2.weight(.semibold))
                        .tracking(-0.6)
                        .multilineTextAlignment(.leading)
                    if let modelNotice {
                        noticeText(modelNotice)
                    } else if let emptyStateDescription {
                        Text(emptyStateDescription)
                            .font(.body)
                            .lineSpacing(3)
                            .foregroundStyle(modelIsReady ? DesignTokens.secondaryContentColor : DesignTokens.contentColor)
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityIdentifier("chat.empty.description")
                    }
                }
                if modelIsReady {
                    suggestionsView
                } else if selectedModel == nil {
                    modelChoices.picker {
                        Label("model.picker.title", systemImage: "cpu")
                            .font(.callout.weight(.semibold))
                            .padding(.horizontal, 16).frame(minHeight: 44)
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill))
                    .accessibilityIdentifier("chat.model.configuration.action")
                } else if selectedModel?.isWebBackend == true,
                          hostConnectionPhase == .checking || hostConnectionPhase == .notApplicable {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityLabel(Text("chat.empty.host_checking"))
                        .accessibilityIdentifier("chat.empty.host_checking")
                } else if hostConnectionPhase != .unavailable || selectedModel?.isWebBackend != true {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 14) { recoveryActions }
                        VStack(alignment: .leading, spacing: 8) { recoveryActions }
                    }
                }
            }
        }
        .foregroundStyle(DesignTokens.contentColor)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 18)
        .padding(.vertical, 24)
        .frame(maxWidth: 960, alignment: .leading)
    }

    private func setupOption(
        _ title: String.LocalizationValue, description: String.LocalizationValue, icon: String,
        identifier: String, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            NolaSetupLabel(icon: icon, title: String(localized: title), detail: String(localized: description)) {
                Image(systemName: "chevron.forward").accessibilityHidden(true)
            }
            .padding(DesignTokens.spacing_lg)
            .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileCard)
        .accessibilityIdentifier(identifier)
    }

    @ViewBuilder
    private var recoveryActions: some View {
        Button(action: onPrimaryAction) {
            Label(primaryActionTitle, systemImage: hostConnectionPhase == .unavailable ? "arrow.clockwise" : "cpu")
                .font(.callout.weight(.semibold))
                .padding(.horizontal, 16)
                .frame(minHeight: 44)
        }
        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill))
        if hostConnectionPhase == .unavailable, let onOpenHost {
            Button(action: onOpenHost) {
                Text("chat.empty.configure_host")
                    .foregroundStyle(DesignTokens.contentColor)
                    .font(.callout.weight(.medium))
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
    }

    private var suggestionsView: some View {
        let items = suggestions
        return ViewThatFits(in: .horizontal) {
            if horizontalSizeClass == .regular && typeSize <= .large {
                HStack(alignment: .top, spacing: 12) {
                    ForEach(items) { item in
                        suggestionButton(item, verticalCard: true)
                            .frame(minWidth: 180)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
            }
            VStack(spacing: 10) {
                ForEach(items) { item in
                    suggestionButton(item, verticalCard: false)
                        .padding(.horizontal, 14)
                        .hubGlass(in: RoundedRectangle(cornerRadius: DesignTokens.radius_lg, style: .continuous), showShadow: false)
                }
            }
        }
    }

    private func suggestionButton(_ item: SuggestionItem, verticalCard: Bool) -> some View {
        let layout = verticalCard
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
            : AnyLayout(HStackLayout(spacing: 12))
        return Button {
            NolaHaptics.selection()
            onSuggestion(item.prompt)
        } label: {
            layout {
                Image(systemName: item.symbol)
                    .font(.body)
                    .frame(width: 22)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    Text(item.title).font(.subheadline.weight(.semibold))
                    Text(item.prompt)
                        .font(.footnote)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .lineSpacing(2)
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                if !verticalCard { suggestionArrow }
            }
            .foregroundStyle(DesignTokens.contentColor)
            .overlay(alignment: .topTrailing) {
                if verticalCard { suggestionArrow }
            }
            .frame(minHeight: verticalCard ? 88 : 48, alignment: verticalCard ? .topLeading : .leading)
            .padding(.vertical, verticalCard ? 14 : 8)
            .padding(.horizontal, verticalCard ? 14 : 0)
            .background {
                if verticalCard {
                    RoundedRectangle(cornerRadius: DesignTokens.radius_xl, style: .continuous)
                        .fill(DesignTokens.surfaceColor)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileCard)
    }

    private var suggestionArrow: some View {
        Image(systemName: "arrow.up.right")
            .font(.footnote.weight(.medium))
            .foregroundStyle(DesignTokens.secondaryContentColor)
            .accessibilityHidden(true)
    }

    private func noticeText(_ message: String) -> some View {
        Text(message)
            .font(.body)
            .lineSpacing(3)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("chat.model.configuration.notice")
    }

    private var emptyStateDescription: String? {
        guard let selectedModel else { return String(localized: "chat.setup.pickBody") }
        if selectedModel.isWebBackend {
            switch hostConnectionPhase {
            case .checking, .notApplicable:
                return String(localized: "chat.empty.mode.host_checking")
            case .unavailable:
                return nil
            case .unconfigured:
                return String(localized: "chat.empty.mode.host_unconfigured")
            case .connected:
                break
            }
            return hybridDeviceToolsEnabled
                ? String(localized: "chat.empty.mode.hybrid")
                : String(localized: "chat.empty.mode.host")
        }
        return L10n.chatEmptySubtitle
    }

    private var modelIsReady: Bool {
        guard let selectedModel else { return false }
        return !selectedModel.isWebBackend || hostConnectionPhase == .connected
    }

    private var primaryActionTitle: String {
        if selectedModel?.isWebBackend == true {
            if hostConnectionPhase == .unavailable {
                return NSLocalizedString("chat.empty.retry_host", value: "Retry connection", comment: "Retry host from empty chat")
            }
            if !modelIsReady {
                return NSLocalizedString("chat.empty.configure_host", value: "Configure host", comment: "Configure host from empty chat")
            }
        }
        return NSLocalizedString("model.picker.title", comment: "Select model action")
    }

}

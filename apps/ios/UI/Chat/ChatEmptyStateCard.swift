// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ChatEmptyStateCard logic in the iOS UI layer.
// - Interfaces:
//   - ChatEmptyStateCard
// - APIs:
//   - none
//
import SwiftUI

struct ChatEmptyStateCard: View {
    let hasModels: Bool
    let selectedModel: ModelInfo?
    let hybridDeviceToolsEnabled: Bool
    let hostConnectionPhase: ChatHostConnectionPhase
    let onSuggestion: (String) -> Void
    let onPrimaryAction: () -> Void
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
        if selectedModel?.isWebBackend == true, hostConnectionPhase == .unavailable {
            HStack(spacing: 8) {
                Circle()
                    .fill(DesignTokens.dangerColor)
                    .frame(width: 6, height: 6)
                Text(emptyStateDescription ?? NSLocalizedString("chat.empty.mode.host_unavailable", value: "Nola Server is currently unavailable.", comment: "Unavailable host empty chat description"))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .accessibilityIdentifier("chat.empty.description")
                Spacer(minLength: 4)
                Button(action: onPrimaryAction) {
                    Text(primaryActionTitle)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(DesignTokens.primaryColor)
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
            .frame(maxWidth: 960, alignment: .leading)
        } else {
        VStack(alignment: .leading, spacing: 24) {
            VStack(alignment: .leading, spacing: 8) {
                Text(NSLocalizedString("chat.empty.greeting", value: "Where shall we start?", comment: "Chat empty greeting"))
                    .font(.title2.weight(.semibold))
                    .tracking(-0.6)
                    .foregroundStyle(DesignTokens.contentColor)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)

                if let emptyStateDescription {
                    Text(emptyStateDescription)
                        .font(.subheadline)
                        .lineSpacing(3)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityIdentifier("chat.empty.description")
                }
            }

            if hasModels && modelIsReady {
                let items = suggestions
                ViewThatFits(in: .horizontal) {
                    if horizontalSizeClass == .regular && typeSize <= .large {
                        HStack(alignment: .top, spacing: 12) {
                            ForEach(items) { item in
                                suggestionButton(item, verticalCard: true)
                                    .frame(minWidth: 180)
                            }
                        }
                        .fixedSize(horizontal: false, vertical: true)
                    }
                    VStack(spacing: 0) {
                        ForEach(items) { item in
                            if item.id != items.first?.id {
                                Divider().padding(.leading, 34)
                            }
                            suggestionButton(item, verticalCard: false)
                        }
                    }
                }
            } else if selectedModel?.isWebBackend == true,
                      hostConnectionPhase == .checking || hostConnectionPhase == .notApplicable {
                HStack(spacing: 8) {
                    ProgressView()
                        .controlSize(.small)
                    Text(NSLocalizedString("chat.empty.host_checking", value: "Checking connection", comment: "Checking host action"))
                        .font(.callout.weight(.medium))
                        .foregroundStyle(.secondary)
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("chat.empty.host_checking")
            } else {
                Button(action: onPrimaryAction) {
                    Label(primaryActionTitle, systemImage: "plus")
                        .font(.callout.weight(.semibold))
                        .foregroundStyle(DesignTokens.onActionColor)
                        .padding(.horizontal, 18)
                        .frame(minHeight: 42)
                        .background(Capsule(style: .continuous).fill(DesignTokens.actionColor))
                        .contentShape(Capsule(style: .continuous))
                }
                .buttonStyle(.nolaTactileControl)
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 24)
        .frame(maxWidth: 960, alignment: .leading)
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
                    RoundedRectangle(cornerRadius: 18, style: .continuous)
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

    private var emptyStateDescription: String? {
        guard let selectedModel else { return L10n.chatEmptySubtitle }
        if selectedModel.isWebBackend {
            switch hostConnectionPhase {
            case .checking, .notApplicable:
                return NSLocalizedString("chat.empty.mode.host_checking", value: "Connecting to Nola Server and reading available capabilities…", comment: "Checking host empty chat description")
            case .unavailable:
                return NSLocalizedString("chat.empty.mode.host_unavailable", value: "Nola Server is currently unavailable. Check that Nola on your Mac is running and reachable.", comment: "Unavailable host empty chat description")
            case .unconfigured:
                return NSLocalizedString("chat.empty.mode.host_unconfigured", value: "Nola Server is not connected yet. Pair with your Mac to use project tools and longer-running tasks.", comment: "Unconfigured host empty chat description")
            case .connected:
                break
            }
            return hybridDeviceToolsEnabled
                ? NSLocalizedString("chat.empty.mode.hybrid", value: "Your Mac can coordinate work and request approved actions on this device.", comment: "Hybrid empty chat description")
                : NSLocalizedString("chat.empty.mode.host", value: "Connected to your Mac for project tools and longer-running work.", comment: "Host empty chat description")
        }
        return L10n.chatEmptySubtitle
    }

    private var modelIsReady: Bool {
        guard let selectedModel else { return false }
        return !selectedModel.isWebBackend || hostConnectionPhase == .connected
    }

    private var primaryActionTitle: String {
        if !hasModels { return NSLocalizedString("model.setup.title", value: "Configure model", comment: "Configure model") }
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

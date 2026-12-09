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
    @Environment(\.colorScheme) private var colorScheme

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
        VStack(alignment: .leading, spacing: 24) {
            VStack(alignment: .leading, spacing: 8) {
                Text(NSLocalizedString("chat.empty.greeting", value: "Where shall we start?", comment: "Chat empty greeting"))
                    .font(.system(size: 30, weight: .bold, design: .default))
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
            .padding(.horizontal, 4)

            if hasModels && modelIsReady {
                let items = suggestions
                if horizontalSizeClass == .compact {
                    VStack(spacing: 10) {
                        ForEach(items) { item in
                            suggestionButton(item, verticalCard: false)
                        }
                    }
                } else {
                    HStack(alignment: .top, spacing: 12) {
                        ForEach(items) { item in
                            suggestionButton(item, verticalCard: true)
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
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
                .padding(.horizontal, 4)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("chat.empty.host_checking")
            } else {
                Button(action: onPrimaryAction) {
                    Text(primaryActionTitle)
                        .font(.callout.weight(.semibold))
                        .padding(.horizontal, 24)
                        .padding(.vertical, 12)
                }
                .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill))
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 24)
        .frame(maxWidth: 600, alignment: .leading)
    }

    private func suggestionButton(_ item: SuggestionItem, verticalCard: Bool) -> some View {
        let cardShape = RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
        let badgeShape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        return Button {
            NolaHaptics.selection()
            onSuggestion(item.prompt)
        } label: {
            Group {
                if verticalCard {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(alignment: .center, spacing: 8) {
                            suggestionIconBadge(item.symbol, shape: badgeShape)
                            Spacer(minLength: 4)
                            Image(systemName: "arrow.up.right")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(DesignTokens.secondaryContentColor.opacity(0.68))
                                .accessibilityHidden(true)
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text(item.title)
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(DesignTokens.contentColor)
                                .lineLimit(1)
                            Text(item.prompt)
                                .font(.system(size: 12))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .lineLimit(2)
                                .lineSpacing(2)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .frame(maxWidth: .infinity, minHeight: 104, maxHeight: .infinity, alignment: .topLeading)
                } else {
                    HStack(alignment: .center, spacing: 12) {
                        suggestionIconBadge(item.symbol, shape: badgeShape)
                        VStack(alignment: .leading, spacing: 3) {
                            Text(item.title)
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(DesignTokens.contentColor)
                                .lineLimit(1)
                            Text(item.prompt)
                                .font(.system(size: 12.5))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .lineLimit(2)
                                .lineSpacing(1.5)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        Image(systemName: "arrow.up.right")
                            .font(.system(size: 11.5, weight: .semibold))
                            .foregroundStyle(DesignTokens.secondaryContentColor.opacity(0.65))
                            .accessibilityHidden(true)
                    }
                    .frame(maxWidth: .infinity, minHeight: 58, alignment: .leading)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 14)
            .background(
                cardShape
                    .fill(colorScheme == .dark ? Color.white.opacity(0.05) : DesignTokens.surfaceColor)
                    .overlay {
                        cardShape
                            .strokeBorder(
                                colorScheme == .dark ? Color.white.opacity(0.14) : Color.black.opacity(0.08),
                                lineWidth: 1
                            )
                    }
            )
            .contentShape(cardShape)
        }
        .buttonStyle(.nolaTactileCard)
    }

    private func suggestionIconBadge(_ icon: String, shape: RoundedRectangle) -> some View {
        Image(systemName: icon)
            .font(.system(size: 13.5, weight: .semibold))
            .foregroundStyle(DesignTokens.contentColor)
            .frame(width: 30, height: 30)
            .background(
                colorScheme == .dark ? Color.white.opacity(0.08) : Color.black.opacity(0.045),
                in: shape
            )
            .overlay {
                shape.strokeBorder(
                    colorScheme == .dark ? Color.white.opacity(0.12) : Color.black.opacity(0.06),
                    lineWidth: 0.75
                )
            }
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

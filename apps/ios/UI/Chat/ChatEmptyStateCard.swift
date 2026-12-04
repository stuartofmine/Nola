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

    private var suggestions: [(String, String)] {
        [
            ("calendar.badge.clock", NSLocalizedString("chat.suggest.schedule", value: "Plan today around my schedule and priorities", comment: "Plan today from priorities")),
            ("waveform.path.ecg", NSLocalizedString("chat.suggest.brainstorm", value: "Summarize important changes in my recent data", comment: "Review recent personal signals")),
            ("doc.text.magnifyingglass", NSLocalizedString("chat.suggest.translate", value: "Analyze an uploaded file and highlight key facts and impact", comment: "Analyze an uploaded file"))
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
                        ForEach(items, id: \.0) { item in
                            suggestionButton(item)
                        }
                    }
                } else {
                    let columns = [GridItem(.adaptive(minimum: 220), spacing: 10)]
                    LazyVGrid(columns: columns, spacing: 10) {
                        ForEach(items, id: \.0) { item in
                            suggestionButton(item)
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

    private func suggestionButton(_ item: (String, String)) -> some View {
        Button {
            NolaHaptics.selection()
            onSuggestion(item.1)
        } label: {
            HStack(spacing: 12) {
                ZStack {
                    Circle()
                        .fill(colorScheme == .dark ? Color.white.opacity(0.08) : Color.black.opacity(0.045))
                        .frame(width: 32, height: 32)
                    suggestionIcon(item.0)
                }
                suggestionText(item.1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "arrow.up.right")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(DesignTokens.secondaryContentColor.opacity(0.65))
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 13)
            .frame(maxWidth: .infinity, minHeight: 54, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    .fill(colorScheme == .dark ? Color.white.opacity(0.045) : DesignTokens.surfaceColor)
                    .overlay {
                        RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                    }
            )
            .contentShape(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        }
        .buttonStyle(.nolaTactileCard)
    }

    private func suggestionIcon(_ icon: String) -> some View {
        Image(systemName: icon)
            .font(.system(size: 15, weight: .medium))
            .foregroundStyle(DesignTokens.secondaryContentColor)
            .accessibilityHidden(true)
    }

    private func suggestionText(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 13.5, weight: .medium))
            .lineSpacing(2)
            .foregroundStyle(DesignTokens.contentColor)
            .multilineTextAlignment(.leading)
            .lineLimit(3)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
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

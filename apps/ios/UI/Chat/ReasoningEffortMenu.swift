// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

nonisolated enum ReasoningEffortPresentation {
    static var title: String { label("title") }
    static func label(_ value: String) -> String {
        if let tokens = Int(value), tokens > 0 {
            return "\(tokens) tokens"
        }
        return NSLocalizedString("reasoning.effort." + value, tableName: "Reasoning", value: value, comment: "Model reasoning effort")
    }
}

struct ReasoningEffortMenu: View {
    let efforts: [String]
    let preference: String
    var disabled = false
    var compact = false
    let select: (String) -> Void

    var body: some View {
        if !efforts.isEmpty {
            Menu {
                Picker(ReasoningEffortPresentation.title, selection: Binding(get: { preference }, set: select)) {
                    Text(ReasoningEffortPresentation.label("automatic")).tag("automatic")
                    ForEach(efforts, id: \.self) { effort in
                        Text(ReasoningEffortPresentation.label(effort)).tag(effort)
                    }
                    if preference != "automatic", !efforts.contains(preference) {
                        Text(ReasoningEffortPresentation.label(preference)).tag(preference)
                    }
                }
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "brain").font(.system(size: compact ? 17 : 11, weight: .medium))
                    if compact {
                        Text(ReasoningEffortPresentation.title + " · " + ReasoningEffortPresentation.label(preference))
                    } else {
                        Text(ReasoningEffortPresentation.label(preference)).lineLimit(1)
                        Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold))
                    }
                }
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(preference == "automatic" ? DesignTokens.secondaryContentColor : DesignTokens.contentColor)
                .padding(.horizontal, compact ? 0 : 9)
                .padding(.vertical, 6)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain).disabled(disabled)
            .accessibilityLabel(ReasoningEffortPresentation.title)
            .accessibilityValue(ReasoningEffortPresentation.label(preference))
            .accessibilityIdentifier("chat.composer.reasoning")
        }
    }
}

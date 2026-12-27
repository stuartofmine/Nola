// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// Decorative identity beside the message; the complete accessible name is
/// rendered once by AppleExpertName in the external identity column.
struct AppleExpertAvatar: View {
    let name: String
    var tint: AppleExpertBubbleColor? = nil
    @Environment(\.colorScheme) private var colorScheme
    @ScaledMetric(relativeTo: .caption) private var diameter: CGFloat = 28

    init(name: String, size: CGFloat = 28, tint: AppleExpertBubbleColor? = nil) {
        self.name = name
        self.tint = tint
        _diameter = ScaledMetric(wrappedValue: size, relativeTo: .caption)
    }

    var body: some View {
        let initial = String(name.trimmingCharacters(in: .whitespacesAndNewlines).prefix(1)).uppercased()
        let cornerRadius = max(8, diameter * 0.34)
        let accent = tint?.accent(colorScheme)
        Text(initial.isEmpty ? "E" : initial)
            .font(.system(size: max(11, diameter * 0.44), weight: .semibold, design: .rounded))
            .foregroundStyle(accent ?? .primary)
            .frame(width: diameter, height: diameter)
            .background(
                accent.map { $0.opacity(colorScheme == .dark ? 0.18 : 0.13) } ?? Color.primary.opacity(0.06),
                in: RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                    .strokeBorder(
                        accent.map { $0.opacity(colorScheme == .dark ? 0.36 : 0.24) } ?? Color.primary.opacity(0.08),
                        lineWidth: 0.75
                    )
            )
            .accessibilityHidden(true)
    }
}

struct AppleExpertName: View {
    let name: String
    var alignment: HorizontalAlignment = .leading
    @ScaledMetric(relativeTo: .caption) private var textSize: CGFloat = 12

    var body: some View {
        Text(name)
            .font(.system(size: max(12, textSize), weight: .semibold))
            .foregroundStyle(.primary)
            .multilineTextAlignment(alignment == .center ? .center : .leading)
            .lineLimit(nil)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: alignment == .center ? .center : .leading)
    }
}

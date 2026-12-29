// SPDX-License-Identifier: AGPL-3.0-only
// GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
// Regenerate via: python3 scripts/generate_design_tokens.py

import SwiftUI

/// The colour of a Bot or an expert. Core names it; this file only holds its values.
nonisolated enum AppleIdentityColor: String, CaseIterable, Identifiable, Sendable {
    case red, orange, yellow, green, teal, blue, purple, pink
    var id: String { rawValue }
    var localizationKey: String { "expert.color.\(rawValue)" }

    /// Older hosts send no colour or a name that this app does not know.
    init(core name: String?) { self = name.flatMap(Self.init(rawValue:)) ?? .blue }

    /// For text, symbols and tints on a page.
    func accent(_ scheme: ColorScheme) -> Color { Self.color(scheme == .dark ? darkAccentHex : solidHex) }
    /// Below a white initial. It is the same in light and dark.
    var solid: Color { Self.color(solidHex) }
    /// Behind a whole reply.
    func fill(_ scheme: ColorScheme) -> Color { Self.color(scheme == .dark ? darkBubbleHex : lightBubbleHex) }

    private static func color(_ hex: UInt32) -> Color {
        Color(red: Double((hex >> 16) & 255) / 255, green: Double((hex >> 8) & 255) / 255, blue: Double(hex & 255) / 255)
    }
    private var solidHex: UInt32 {
        switch self {
        case .red: 0xC63746
        case .orange: 0xC05011
        case .yellow: 0x946C08
        case .green: 0x178255
        case .teal: 0x0F8080
        case .blue: 0x2563EB
        case .purple: 0x7144C6
        case .pink: 0xBD357D
        }
    }
    private var darkAccentHex: UInt32 {
        switch self {
        case .red: 0xF07B7B
        case .orange: 0xF29E5B
        case .yellow: 0xE5C158
        case .green: 0x5CC689
        case .teal: 0x52C0CC
        case .blue: 0x6AA8F0
        case .purple: 0xB692E8
        case .pink: 0xEC82B4
        }
    }
    private var lightBubbleHex: UInt32 {
        switch self {
        case .red: 0xF8F1F1
        case .orange: 0xF8F4EF
        case .yellow: 0xF7F6ED
        case .green: 0xF1F6F2
        case .teal: 0xEFF6F6
        case .blue: 0xF2F6F8
        case .purple: 0xF6F3F7
        case .pink: 0xF8F2F5
        }
    }
    private var darkBubbleHex: UInt32 {
        switch self {
        case .red: 0x1C1313
        case .orange: 0x1C1712
        case .yellow: 0x1A190F
        case .green: 0x111A14
        case .teal: 0x101A1B
        case .blue: 0x11171B
        case .purple: 0x18141C
        case .pink: 0x1C1318
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
// Regenerate via: python3 scripts/generate_design_tokens.py

import SwiftUI

nonisolated enum NolaReplyMotion {
    static let handoff = 0.2
    static let leave = 0.1
    static let delay = 0.14
    static let pulse = 1.56
    static let sweep = 1.84
    static let append = 0.3
    static let appendOpacity = 0.24
    static let dotEm = 0.64
    static let pulseScale = 0.78
    static let pulseOpacity = 0.56
    static let bandFraction = 0.72
    static let activeOpacity = 0.68
    static let detailFraction = 0.5
    static let hold = 0.4
    static let step = 0.034
    static let holdFromFraction = 0.1
    static let holdToFraction = 0.78
}

public struct AppleButtonVariantTokens: Sendable {
    public let fill: Color
    public let hoverFill: Color
    public let pressedFill: Color
    public let disabledFill: Color
    public let border: Color
    public let hoverBorder: Color
    public let disabledBorder: Color
    public let foreground: Color
    public let disabledForeground: Color
}

public struct AppleGhostButtonTokens: Sendable {
    public let fill: Color
    public let hoverFill: Color
    public let pressedFill: Color
    public let foreground: Color
    public let disabledForeground: Color
}

public struct AppleChoiceButtonTokens: Sendable {
    public let fill: Color
    public let selectedFill: Color
    public let border: Color
    public let selectedBorder: Color
    public let foreground: Color
    public let selectedForeground: Color
}

public struct AppleButtonPalette: Sendable {
    public let primary: AppleButtonVariantTokens
    public let secondary: AppleButtonVariantTokens
    public let destructive: AppleButtonVariantTokens
    public let destructiveProminent: AppleButtonVariantTokens
    public let ghost: AppleGhostButtonTokens
    public let choice: AppleChoiceButtonTokens
}

public enum AppleButtonTokens {
    public static let light = AppleButtonPalette(
        primary:
            AppleButtonVariantTokens(
                fill: Color(red: 0.0941, green: 0.0941, blue: 0.1059),
                hoverFill: Color(red: 0.1529, green: 0.1529, blue: 0.1647),
                pressedFill: Color(red: 0.0353, green: 0.0353, blue: 0.0431),
                disabledFill: Color(red: 0.0941, green: 0.0941, blue: 0.1059, opacity: 0.0800),
                border: Color(red: 0.0941, green: 0.0941, blue: 0.1059),
                hoverBorder: Color(red: 0.1529, green: 0.1529, blue: 0.1647),
                disabledBorder: Color(red: 0.0941, green: 0.0941, blue: 0.1059, opacity: 0.1200),
                foreground: Color(red: 1.0000, green: 1.0000, blue: 1.0000),
                disabledForeground: Color(red: 0.3373, green: 0.3373, blue: 0.3765)
            ),
        secondary:
            AppleButtonVariantTokens(
                fill: Color(red: 1.0000, green: 1.0000, blue: 1.0000),
                hoverFill: Color(red: 0.9569, green: 0.9569, blue: 0.9647),
                pressedFill: Color(red: 0.9098, green: 0.9098, blue: 0.9294),
                disabledFill: Color(red: 0.9647, green: 0.9647, blue: 0.9725),
                border: Color(red: 0.8980, green: 0.8980, blue: 0.9176),
                hoverBorder: Color(red: 0.7804, green: 0.7804, blue: 0.8078),
                disabledBorder: Color(red: 0.8980, green: 0.8980, blue: 0.9176),
                foreground: Color(red: 0.0667, green: 0.0667, blue: 0.0745),
                disabledForeground: Color(red: 0.4314, green: 0.4314, blue: 0.4706)
            ),
        destructive:
            AppleButtonVariantTokens(
                fill: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.0800),
                hoverFill: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.1400),
                pressedFill: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.2000),
                disabledFill: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.0400),
                border: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.2600),
                hoverBorder: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.4200),
                disabledBorder: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.1400),
                foreground: Color(red: 0.7216, green: 0.1451, blue: 0.1451),
                disabledForeground: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.4800)
            ),
        destructiveProminent:
            AppleButtonVariantTokens(
                fill: Color(red: 0.7216, green: 0.1451, blue: 0.1451),
                hoverFill: Color(red: 0.6196, green: 0.1216, blue: 0.1216),
                pressedFill: Color(red: 0.5255, green: 0.1020, blue: 0.1020),
                disabledFill: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.2400),
                border: Color(red: 0.7216, green: 0.1451, blue: 0.1451),
                hoverBorder: Color(red: 0.6196, green: 0.1216, blue: 0.1216),
                disabledBorder: Color(red: 0.7216, green: 0.1451, blue: 0.1451, opacity: 0.2400),
                foreground: Color(red: 1.0000, green: 1.0000, blue: 1.0000),
                disabledForeground: Color(red: 1.0000, green: 1.0000, blue: 1.0000, opacity: 0.7200)
            ),
        ghost:
            AppleGhostButtonTokens(
                fill: Color.clear,
                hoverFill: Color(red: 0.0667, green: 0.0667, blue: 0.0745, opacity: 0.0600),
                pressedFill: Color(red: 0.0667, green: 0.0667, blue: 0.0745, opacity: 0.1100),
                foreground: Color(red: 0.0667, green: 0.0667, blue: 0.0745),
                disabledForeground: Color(red: 0.4314, green: 0.4314, blue: 0.4706)
            ),
        choice:
            AppleChoiceButtonTokens(
                fill: Color(red: 0.9373, green: 0.9373, blue: 0.9490),
                selectedFill: Color(red: 0.0941, green: 0.0941, blue: 0.1059),
                border: Color(red: 0.8980, green: 0.8980, blue: 0.9176),
                selectedBorder: Color(red: 0.0941, green: 0.0941, blue: 0.1059),
                foreground: Color(red: 0.0667, green: 0.0667, blue: 0.0745),
                selectedForeground: Color(red: 1.0000, green: 1.0000, blue: 1.0000)
            )
    )

    public static let dark = AppleButtonPalette(
        primary:
            AppleButtonVariantTokens(
                fill: Color(red: 0.9608, green: 0.9608, blue: 0.9686),
                hoverFill: Color(red: 1.0000, green: 1.0000, blue: 1.0000),
                pressedFill: Color(red: 0.8471, green: 0.8471, blue: 0.8706),
                disabledFill: Color(red: 0.9608, green: 0.9608, blue: 0.9686, opacity: 0.1000),
                border: Color(red: 0.9608, green: 0.9608, blue: 0.9686),
                hoverBorder: Color(red: 1.0000, green: 1.0000, blue: 1.0000),
                disabledBorder: Color(red: 0.9608, green: 0.9608, blue: 0.9686, opacity: 0.1200),
                foreground: Color(red: 0.0000, green: 0.0000, blue: 0.0000),
                disabledForeground: Color(red: 0.6588, green: 0.6588, blue: 0.7059)
            ),
        secondary:
            AppleButtonVariantTokens(
                fill: Color(red: 0.1490, green: 0.1490, blue: 0.1647),
                hoverFill: Color(red: 0.1882, green: 0.1882, blue: 0.2039),
                pressedFill: Color(red: 0.2235, green: 0.2235, blue: 0.2431),
                disabledFill: Color(red: 0.9608, green: 0.9608, blue: 0.9686, opacity: 0.0400),
                border: Color(red: 0.2431, green: 0.2431, blue: 0.2667),
                hoverBorder: Color(red: 0.3373, green: 0.3373, blue: 0.3765),
                disabledBorder: Color(red: 0.9608, green: 0.9608, blue: 0.9686, opacity: 0.1000),
                foreground: Color(red: 0.9608, green: 0.9608, blue: 0.9686),
                disabledForeground: Color(red: 0.6588, green: 0.6588, blue: 0.7059)
            ),
        destructive:
            AppleButtonVariantTokens(
                fill: Color(red: 0.9216, green: 0.4784, blue: 0.4784, opacity: 0.1400),
                hoverFill: Color(red: 0.9216, green: 0.4784, blue: 0.4784, opacity: 0.2200),
                pressedFill: Color(red: 0.9216, green: 0.4784, blue: 0.4784, opacity: 0.3000),
                disabledFill: Color(red: 0.9216, green: 0.4784, blue: 0.4784, opacity: 0.0600),
                border: Color(red: 0.9216, green: 0.4784, blue: 0.4784, opacity: 0.3200),
                hoverBorder: Color(red: 0.9216, green: 0.4784, blue: 0.4784, opacity: 0.4800),
                disabledBorder: Color(red: 0.9216, green: 0.4784, blue: 0.4784, opacity: 0.1600),
                foreground: Color(red: 1.0000, green: 0.5804, blue: 0.5804),
                disabledForeground: Color(red: 1.0000, green: 0.5804, blue: 0.5804, opacity: 0.4500)
            ),
        destructiveProminent:
            AppleButtonVariantTokens(
                fill: Color(red: 0.7882, green: 0.2314, blue: 0.2471),
                hoverFill: Color(red: 0.8392, green: 0.2706, blue: 0.2902),
                pressedFill: Color(red: 0.7020, green: 0.1961, blue: 0.2118),
                disabledFill: Color(red: 0.7882, green: 0.2314, blue: 0.2471, opacity: 0.2800),
                border: Color(red: 1.0000, green: 1.0000, blue: 1.0000, opacity: 0.1600),
                hoverBorder: Color(red: 1.0000, green: 1.0000, blue: 1.0000, opacity: 0.2400),
                disabledBorder: Color(red: 1.0000, green: 1.0000, blue: 1.0000, opacity: 0.0800),
                foreground: Color(red: 1.0000, green: 1.0000, blue: 1.0000),
                disabledForeground: Color(red: 1.0000, green: 1.0000, blue: 1.0000, opacity: 0.5500)
            ),
        ghost:
            AppleGhostButtonTokens(
                fill: Color.clear,
                hoverFill: Color(red: 0.3882, green: 0.4000, blue: 0.9451, opacity: 0.1400),
                pressedFill: Color(red: 0.3882, green: 0.4000, blue: 0.9451, opacity: 0.2200),
                foreground: Color(red: 0.8863, green: 0.9098, blue: 0.9412),
                disabledForeground: Color(red: 0.8863, green: 0.9098, blue: 0.9412, opacity: 0.4200)
            ),
        choice:
            AppleChoiceButtonTokens(
                fill: Color(red: 0.1490, green: 0.1490, blue: 0.1647),
                selectedFill: Color(red: 0.9608, green: 0.9608, blue: 0.9686),
                border: Color(red: 1.0000, green: 1.0000, blue: 1.0000, opacity: 0.1100),
                selectedBorder: Color(red: 0.9608, green: 0.9608, blue: 0.9686),
                foreground: Color(red: 0.9608, green: 0.9608, blue: 0.9686),
                selectedForeground: Color(red: 0.0000, green: 0.0000, blue: 0.0000)
            )
    )

    public static func palette(for colorScheme: ColorScheme) -> AppleButtonPalette {
        colorScheme == .dark ? dark : light
    }
}

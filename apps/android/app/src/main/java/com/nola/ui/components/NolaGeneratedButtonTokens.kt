// SPDX-License-Identifier: Apache-2.0
// GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
// Regenerate via: python3 scripts/generate_design_tokens.py

package com.nola.ui.components

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color

@Immutable
data class NolaButtonVariantTokens(
    val fill: Color,
    val hoverFill: Color,
    val pressedFill: Color,
    val disabledFill: Color,
    val border: Color,
    val hoverBorder: Color,
    val disabledBorder: Color,
    val foreground: Color,
    val disabledForeground: Color,
)

@Immutable
data class NolaGhostButtonTokens(
    val fill: Color,
    val hoverFill: Color,
    val pressedFill: Color,
    val foreground: Color,
    val disabledForeground: Color,
)

@Immutable
data class NolaChoiceButtonTokens(
    val fill: Color,
    val selectedFill: Color,
    val border: Color,
    val selectedBorder: Color,
    val foreground: Color,
    val selectedForeground: Color,
)

@Immutable
data class NolaButtonPalette(
    val primary: NolaButtonVariantTokens,
    val secondary: NolaButtonVariantTokens,
    val destructive: NolaButtonVariantTokens,
    val destructiveProminent: NolaButtonVariantTokens,
    val ghost: NolaGhostButtonTokens,
    val choice: NolaChoiceButtonTokens,
)

object NolaButtonTokens {
    val light: NolaButtonPalette = NolaButtonPalette(
        primary =
            NolaButtonVariantTokens(
                fill = Color(0xFF18181B),
                hoverFill = Color(0xFF27272A),
                pressedFill = Color(0xFF09090B),
                disabledFill = Color(0x1418181B),
                border = Color(0xFF18181B),
                hoverBorder = Color(0xFF27272A),
                disabledBorder = Color(0x1F18181B),
                foreground = Color(0xFFFFFFFF),
                disabledForeground = Color(0xFF565660),
            ),
        secondary =
            NolaButtonVariantTokens(
                fill = Color(0xFFFFFFFF),
                hoverFill = Color(0xFFF4F4F6),
                pressedFill = Color(0xFFE8E8ED),
                disabledFill = Color(0xFFF6F6F8),
                border = Color(0xFFE5E5EA),
                hoverBorder = Color(0xFFC7C7CE),
                disabledBorder = Color(0xFFE5E5EA),
                foreground = Color(0xFF111113),
                disabledForeground = Color(0xFF6E6E78),
            ),
        destructive =
            NolaButtonVariantTokens(
                fill = Color(0x14B82525),
                hoverFill = Color(0x24B82525),
                pressedFill = Color(0x33B82525),
                disabledFill = Color(0x0AB82525),
                border = Color(0x42B82525),
                hoverBorder = Color(0x6BB82525),
                disabledBorder = Color(0x24B82525),
                foreground = Color(0xFFB82525),
                disabledForeground = Color(0x7AB82525),
            ),
        destructiveProminent =
            NolaButtonVariantTokens(
                fill = Color(0xFFB82525),
                hoverFill = Color(0xFF9E1F1F),
                pressedFill = Color(0xFF861A1A),
                disabledFill = Color(0x3DB82525),
                border = Color(0xFFB82525),
                hoverBorder = Color(0xFF9E1F1F),
                disabledBorder = Color(0x3DB82525),
                foreground = Color(0xFFFFFFFF),
                disabledForeground = Color(0xB8FFFFFF),
            ),
        ghost =
            NolaGhostButtonTokens(
                fill = Color.Transparent,
                hoverFill = Color(0x0F111113),
                pressedFill = Color(0x1C111113),
                foreground = Color(0xFF111113),
                disabledForeground = Color(0xFF6E6E78),
            ),
        choice =
            NolaChoiceButtonTokens(
                fill = Color(0xFFEFEFF2),
                selectedFill = Color(0xFF18181B),
                border = Color(0xFFE5E5EA),
                selectedBorder = Color(0xFF18181B),
                foreground = Color(0xFF111113),
                selectedForeground = Color(0xFFFFFFFF),
            ),
    )

    val dark: NolaButtonPalette = NolaButtonPalette(
        primary =
            NolaButtonVariantTokens(
                fill = Color(0xFF2563EB),
                hoverFill = Color(0xFF3B82F6),
                pressedFill = Color(0xFF1D4ED8),
                disabledFill = Color(0x243B82F6),
                border = Color(0x8C60A5FA),
                hoverBorder = Color(0xB893C5FD),
                disabledBorder = Color(0x2960A5FA),
                foreground = Color(0xFFFFFFFF),
                disabledForeground = Color(0x73FFFFFF),
            ),
        secondary =
            NolaButtonVariantTokens(
                fill = Color(0x1F6366F1),
                hoverFill = Color(0x336366F1),
                pressedFill = Color(0x476366F1),
                disabledFill = Color(0x0D6366F1),
                border = Color(0x3894B3FF),
                hoverBorder = Color(0x61A5B4FC),
                disabledBorder = Color(0x1A94B3FF),
                foreground = Color(0xFFE2E8F0),
                disabledForeground = Color(0x73E2E8F0),
            ),
        destructive =
            NolaButtonVariantTokens(
                fill = Color(0x24EB7A7A),
                hoverFill = Color(0x38EB7A7A),
                pressedFill = Color(0x4CEB7A7A),
                disabledFill = Color(0x0FEB7A7A),
                border = Color(0x52EB7A7A),
                hoverBorder = Color(0x7AEB7A7A),
                disabledBorder = Color(0x29EB7A7A),
                foreground = Color(0xFFFF9494),
                disabledForeground = Color(0x73FF9494),
            ),
        destructiveProminent =
            NolaButtonVariantTokens(
                fill = Color(0xFFC93B3F),
                hoverFill = Color(0xFFD6454A),
                pressedFill = Color(0xFFB33236),
                disabledFill = Color(0x47C93B3F),
                border = Color(0x29FFFFFF),
                hoverBorder = Color(0x3DFFFFFF),
                disabledBorder = Color(0x14FFFFFF),
                foreground = Color(0xFFFFFFFF),
                disabledForeground = Color(0x8CFFFFFF),
            ),
        ghost =
            NolaGhostButtonTokens(
                fill = Color.Transparent,
                hoverFill = Color(0x246366F1),
                pressedFill = Color(0x386366F1),
                foreground = Color(0xFFE2E8F0),
                disabledForeground = Color(0x6BE2E8F0),
            ),
        choice =
            NolaChoiceButtonTokens(
                fill = Color(0xFF151D30),
                selectedFill = Color(0xFF2563EB),
                border = Color(0x2E94B3FF),
                selectedBorder = Color(0xA660A5FA),
                foreground = Color(0xFFCBD5E1),
                selectedForeground = Color(0xFFFFFFFF),
            ),
    )

    fun palette(isDark: Boolean): NolaButtonPalette = if (isDark) dark else light
}

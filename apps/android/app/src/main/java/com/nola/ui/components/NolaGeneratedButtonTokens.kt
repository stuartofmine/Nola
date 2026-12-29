// SPDX-License-Identifier: AGPL-3.0-only
// GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
// Regenerate via: python3 scripts/generate_design_tokens.py

package com.nola.ui.components

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color

internal object NolaReplyMotion {
    const val handoffMs = 200
    const val leaveMs = 100
    const val delayMs = 140
    const val pulseMs = 1560
    const val sweepMs = 1840
    const val appendMs = 300
    const val appendOpacity = 0.24f
    const val dotEm = 0.64f
    const val pulseScale = 0.78f
    const val pulseOpacity = 0.56f
    const val bandFraction = 0.72f
    const val activeOpacity = 0.68f
    const val detailFraction = 0.5f
    const val holdMs = 400
    const val stepMs = 34
    const val holdFromFraction = 0.1f
    const val holdToFraction = 0.78f
}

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
                fill = Color(0xFFF5F5F7),
                hoverFill = Color(0xFFFFFFFF),
                pressedFill = Color(0xFFD8D8DE),
                disabledFill = Color(0x1AF5F5F7),
                border = Color(0xFFF5F5F7),
                hoverBorder = Color(0xFFFFFFFF),
                disabledBorder = Color(0x1FF5F5F7),
                foreground = Color(0xFF000000),
                disabledForeground = Color(0xFFA8A8B4),
            ),
        secondary =
            NolaButtonVariantTokens(
                fill = Color(0xFF26262A),
                hoverFill = Color(0xFF303034),
                pressedFill = Color(0xFF39393E),
                disabledFill = Color(0x0AF5F5F7),
                border = Color(0xFF3E3E44),
                hoverBorder = Color(0xFF565660),
                disabledBorder = Color(0x1AF5F5F7),
                foreground = Color(0xFFF5F5F7),
                disabledForeground = Color(0xFFA8A8B4),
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
                fill = Color(0xFF26262A),
                selectedFill = Color(0xFFF5F5F7),
                border = Color(0x1CFFFFFF),
                selectedBorder = Color(0xFFF5F5F7),
                foreground = Color(0xFFF5F5F7),
                selectedForeground = Color(0xFF000000),
            ),
    )

    fun palette(isDark: Boolean): NolaButtonPalette = if (isDark) dark else light
}

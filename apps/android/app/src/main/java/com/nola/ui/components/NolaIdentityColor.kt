// SPDX-License-Identifier: AGPL-3.0-only
// GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
// Regenerate via: python3 scripts/generate_design_tokens.py

package com.nola.ui.components

import androidx.annotation.StringRes
import androidx.compose.ui.graphics.Color
import com.nola.R

/** The colour of a Bot or an expert. Core names it; this file only holds its values. */
internal enum class NolaIdentityColor(
    val key: String, @StringRes val label: Int,
    private val solidArgb: Long, private val darkAccentArgb: Long, private val lightBubbleArgb: Long, private val darkBubbleArgb: Long,
) {
    Red("red", R.string.expert_color_red, 0xFFC63746, 0xFFF07B7B, 0xFFF8F1F1, 0xFF1C1313),
    Orange("orange", R.string.expert_color_orange, 0xFFC05011, 0xFFF29E5B, 0xFFF8F4EF, 0xFF1C1712),
    Yellow("yellow", R.string.expert_color_yellow, 0xFF946C08, 0xFFE5C158, 0xFFF7F6ED, 0xFF1A190F),
    Green("green", R.string.expert_color_green, 0xFF178255, 0xFF5CC689, 0xFFF1F6F2, 0xFF111A14),
    Teal("teal", R.string.expert_color_teal, 0xFF0F8080, 0xFF52C0CC, 0xFFEFF6F6, 0xFF101A1B),
    Blue("blue", R.string.expert_color_blue, 0xFF2563EB, 0xFF6AA8F0, 0xFFF2F6F8, 0xFF11171B),
    Purple("purple", R.string.expert_color_purple, 0xFF7144C6, 0xFFB692E8, 0xFFF6F3F7, 0xFF18141C),
    Pink("pink", R.string.expert_color_pink, 0xFFBD357D, 0xFFEC82B4, 0xFFF8F2F5, 0xFF1C1318);

    /** For text, icons and tints on a page. */
    fun accent(dark: Boolean): Color = Color(if (dark) darkAccentArgb else solidArgb)
    /** Below a white initial. It is the same in light and dark. */
    val solid: Color get() = Color(solidArgb)
    /** Behind a whole reply. */
    fun bubble(dark: Boolean): Color = Color(if (dark) darkBubbleArgb else lightBubbleArgb)

    companion object {
        /** Older hosts send no colour or a name that this app does not know. */
        fun fromCore(name: String?): NolaIdentityColor = entries.firstOrNull { it.key == name } ?: Blue
    }
}

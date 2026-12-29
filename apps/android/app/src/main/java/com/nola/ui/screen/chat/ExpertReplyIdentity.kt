// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaIdentityColor
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.SemanticsPropertyReceiver
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.rememberTextMeasurer

internal val ExpertReplyStreamingKey = SemanticsPropertyKey<Boolean>("ExpertReplyStreaming")
internal var SemanticsPropertyReceiver.expertReplyStreaming by ExpertReplyStreamingKey
internal val ExpertReplyThinkingLengthKey = SemanticsPropertyKey<Int>("ExpertReplyThinkingLength")
internal var SemanticsPropertyReceiver.expertReplyThinkingLength by ExpertReplyThinkingLengthKey

internal fun expertInitials(name: String): String = name.trim().split(Regex("\\s+"))
    .filter { it.isNotBlank() }.take(2).joinToString("") { word ->
        String(Character.toChars(word.codePointAt(0)))
    }.uppercase(java.util.Locale.ROOT).ifBlank { "?" }

/** An expert's letter in its own colour. The adjacent full name supplies the accessible identity. */
@Composable
internal fun NolaExpertAvatar(name: String, color: String?, size: Dp = 30.dp, modifier: Modifier = Modifier) {
    val dark = NolaColors.isDark
    val accent = NolaIdentityColor.fromCore(color).accent(dark)
    val shape = RoundedCornerShape(size * 0.34f)
    Box(
        modifier.size(size).background(accent.copy(alpha = if (dark) 0.18f else 0.13f), shape)
            .border(0.75.dp, accent.copy(alpha = if (dark) 0.36f else 0.24f), shape).clearAndSetSemantics { },
        contentAlignment = Alignment.Center,
    ) {
        Text(String(Character.toChars(expertInitials(name).codePointAt(0))), color = accent, fontWeight = FontWeight.SemiBold,
            fontSize = (size.value * 0.44f).sp, lineHeight = (size.value * 0.56f).sp, maxLines = 1, softWrap = false)
    }
}

/** Name and avatar occupy the same outside column; neither consumes bubble space. */
@Composable
internal fun ExpertReplyIdentity(name: String, color: String?) {
    Column(Modifier.width(if (LocalConfiguration.current.screenWidthDp < 360) 34.dp else 38.dp).padding(top = 3.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp)) {
        NolaExpertAvatar(name, color)
        Text(name, style = MaterialTheme.typography.labelSmall.copy(fontSize = 12.sp, lineHeight = 18.sp),
            color = MaterialTheme.colorScheme.onSurface, textAlign = TextAlign.Center)
    }
}

/** Bound only short plain prose. Rich Markdown and activity surfaces retain their full layout width. */
@Composable
internal fun expertReplyBubbleWidth(text: String, horizontalPadding: Dp): Dp? {
    if (text.isBlank() || text.length > 512 || text.any { it in "\n\r`*_#>|[]{}$" } ||
        text.startsWith("-") || text.startsWith("+") || Regex("^\\d+[.)]\\s").containsMatchIn(text)) return null
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val measured = measurer.measure(text, style = MaterialTheme.typography.bodyLarge,
        softWrap = false, maxLines = 1)
    return with(density) { measured.size.width.toDp() } + horizontalPadding * 2 + 4.dp
}

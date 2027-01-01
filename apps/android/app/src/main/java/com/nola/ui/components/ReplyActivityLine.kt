// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.animation.core.*
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.layout.layout
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.dp
import com.nola.R
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** A display value only. Never key transitions on a stream delta, timer or pending request ID. */
internal data class ReplyActivityLabel(
    val title: String,
    val status: String? = null,
    val secondary: String? = null,
    val active: Boolean = false,
    val attention: Boolean = false,
    val command: Boolean = false,
    val waiting: Boolean = false,
)

@Composable
internal fun pendingReplyLabel() = ReplyActivityLabel(
    stringResource(R.string.canonical_pending), active = true, waiting = true,
)

@Composable
internal fun reasoningReplyLabel(finished: Boolean) = ReplyActivityLabel(
    stringResource(if (finished) R.string.thinking_process else R.string.chat_thinking), active = !finished,
)

private fun replyFadeIn(appended: Boolean = false) = tween<Float>(
    if (appended) NolaReplyMotion.appendMs else NolaReplyMotion.handoffMs, easing = LinearOutSlowInEasing,
)

/** Only the first visible paragraph of a live response fades in. This survives a
 * lazy row leaving the viewport and does not allocate layers for history. */
@Composable
internal fun rememberReplyEntrance(
    visible: Boolean,
    live: Boolean,
    owner: String,
    appended: Boolean = false,
): Modifier {
    val enteredLive = remember(owner) { live }
    if (!enteredLive && !live) return Modifier
    var shown by rememberSaveableFor(owner) { mutableStateOf(false) }
    if (shown || !visible) return Modifier
    val opacity = remember(owner) { Animatable(if (appended) NolaReplyMotion.appendOpacity else 0f) }
    LaunchedEffect(owner) {
        try {
            opacity.animateTo(1f, replyFadeIn(appended))
        } finally {
            shown = true
        }
    }
    return Modifier.graphicsLayer { alpha = opacity.value }
}

@Composable
internal fun ReplyActivityLine(
    label: ReplyActivityLabel,
    modifier: Modifier = Modifier,
    expanded: Boolean = false,
    onToggle: (() -> Unit)? = null,
) {
    val action = if (onToggle == null) Modifier else Modifier.clickable(
        role = Role.Button, onClickLabel = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand),
        onClick = onToggle,
    ).minimumInteractiveComponentSize()
    val line = modifier.fillMaxWidth().then(action)
        .semantics { label.status?.let { stateDescription = it } }
    // Restoring history must not allocate animation clocks on every row.
    val liveOnEntry = remember { label.active || label.attention }
    if (!liveOnEntry && !label.active && !label.attention) {
        ActivityText(label, line, expandable = onToggle != null, expanded = expanded)
        return
    }
    // Keep one line and one accessibility target. AnimatedContent can retain
    // the outgoing title while the new command is already being drawn.
    // A status change (approval to running, running to finished) can share a
    // title. Only a new title needs to enter. Keep the same command legible.
    val opacity = remember(label.title, label.waiting) {
        Animatable(if (label.waiting) 1f else NolaReplyMotion.appendOpacity)
    }
    LaunchedEffect(opacity) {
        if (opacity.value < 1f) opacity.animateTo(1f, replyFadeIn())
    }
    ActivityText(label, line.graphicsLayer { alpha = opacity.value }, expandable = onToggle != null, expanded = expanded)
}

@Composable
private fun ActivityText(
    label: ReplyActivityLabel,
    modifier: Modifier,
    expandable: Boolean = false,
    expanded: Boolean = false,
) {
    val colors = MaterialTheme.colorScheme
    val style = replyProseStyle()
    val ink = when {
        label.attention -> NolaColors.warning
        label.active -> colors.onSurface.copy(alpha = NolaReplyMotion.activeOpacity).compositeOver(colors.surface)
        else -> colors.onSurfaceVariant
    }
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
        if (label.waiting) {
            ReplyPulse(label.title, style)
            return@Row
        }
        Text(
            label.title,
            Modifier.weight(1f, fill = false).then(if (label.active) activeTextInk(colors.onSurface) else Modifier),
            style = MaterialTheme.typography.bodyMedium.copy(lineHeight = style.lineHeight),
            fontFamily = if (label.command) FontFamily.Monospace else null,
            color = ink, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        if (label.status != null) {
            Text(label.status, style = MaterialTheme.typography.labelMedium,
                color = ink, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (label.secondary != null) {
            Text(label.secondary, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelMedium,
                color = colors.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (expandable) {
            NolaDisclosureChevron(expanded = expanded)
        }
    }
}

/** A typographic em provides the same baseline, font scaling and line box as
 * the first prose glyph. Only the draw pass reads the pulse phase. */
@Composable
private fun ReplyPulse(description: String, style: androidx.compose.ui.text.TextStyle) {
    val color = MaterialTheme.colorScheme.onSurface
    val entrance = remember { Animatable(0f) }
    LaunchedEffect(entrance) {
        entrance.animateTo(1f, tween(NolaReplyMotion.leaveMs, delayMillis = NolaReplyMotion.delayMs))
    }
    val pulse = rememberInfiniteTransition(label = "reply-pulse").animateFloat(
        0f, 1f, infiniteRepeatable(
            tween(NolaReplyMotion.pulseMs / 2, easing = FastOutSlowInEasing), RepeatMode.Reverse,
        ), label = "reply-pulse-phase",
    )
    Text(
        "\u2003", style = style, maxLines = 1,
        modifier = Modifier.clearAndSetSemantics { contentDescription = description }.drawWithCache {
            val radius = (style.fontSize.toPx() * NolaReplyMotion.dotEm).coerceAtMost(size.minDimension) / 2f
            onDrawBehind {
                val t = pulse.value
                drawCircle(
                    color = color,
                    radius = radius * (NolaReplyMotion.pulseScale + (1f - NolaReplyMotion.pulseScale) * t),
                    alpha = entrance.value * (NolaReplyMotion.pulseOpacity + (1f - NolaReplyMotion.pulseOpacity) * t),
                )
            }
        },
    )
}

/** Words that turn out to lead to a step move into the process in one frame. Their room closes gently,
 * so what is read around it does not jump. Growing is never delayed. */
@Composable
internal fun Modifier.closesGently(live: Boolean): Modifier {
    val scope = rememberCoroutineScope()
    val room = remember { ReplyRoom(scope) }
    room.live = room.live || live
    if (!room.live) return this
    return layout { measurable, constraints ->
        val placeable = measurable.measure(constraints)
        layout(placeable.width, room.heightOf(placeable.height, atLeast = 40.dp.roundToPx())) { placeable.place(0, 0) }
    }
}

private class ReplyRoom(private val scope: CoroutineScope) {
    var live = false
    private var last = 0
    private var spare by mutableIntStateOf(0)
    private var closing: Job? = null

    fun heightOf(height: Int, atLeast: Int): Int {
        val lost = last - height
        last = height
        // An animated detail gets smaller in many short steps by itself.
        if (lost > atLeast) {
            spare += lost
            closing?.cancel()
            closing = scope.launch {
                animate(spare.toFloat(), 0f, animationSpec = tween(NolaReplyMotion.handoffMs, easing = LinearOutSlowInEasing)) { value, _ ->
                    spare = value.roundToInt()
                }
            }
        }
        return height + spare
    }
}

/** The gradient and layer are bounded to the short active label. Only draw reads the phase. */
@Composable
private fun activeTextInk(highlight: Color): Modifier {
    val phase = rememberInfiniteTransition(label = "reply-ink").animateFloat(
        0f, 1f, infiniteRepeatable(tween(NolaReplyMotion.sweepMs, easing = LinearEasing)), label = "reply-ink-phase",
    )
    return Modifier.graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }.drawWithCache {
        if (size.width <= 0f) return@drawWithCache onDrawWithContent { drawContent() }
        val width = size.width * NolaReplyMotion.bandFraction
        val band = Brush.horizontalGradient(
            listOf(highlight.copy(alpha = 0f), highlight, highlight.copy(alpha = 0f)),
            startX = 0f, endX = width,
        )
        val bounds = Size(width, size.height)
        onDrawWithContent {
            drawContent()
            val x = (size.width + width) * phase.value - width
            translate(left = x) {
                drawRect(band, topLeft = Offset.Zero, size = bounds, blendMode = BlendMode.SrcAtop)
            }
        }
    }
}

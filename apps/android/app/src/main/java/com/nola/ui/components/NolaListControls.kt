// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.ui.theme.NolaIcons

@Composable
internal fun NolaListSearch(
    value: String,
    placeholder: String,
    onValueChange: (String) -> Unit,
    onSearch: () -> Unit,
    onClear: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        singleLine = true,
        textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.onSurface),
        cursorBrush = SolidColor(colors.primary),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { onSearch() }),
        modifier = modifier.fillMaxWidth(),
    ) { field ->
        Row(
            Modifier
                .heightIn(min = 44.dp)
                .fillMaxWidth()
                .clip(CircleShape)
                .background(NolaColors.glassBrush, CircleShape)
                .border(0.75.dp, NolaColors.hairlineBorder, CircleShape)
                .padding(start = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(painterResource(R.drawable.nola_search), null, Modifier.size(17.dp), tint = colors.onSurfaceVariant)
            Spacer(Modifier.width(9.dp))
            Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                if (value.isEmpty()) Text(placeholder, style = MaterialTheme.typography.bodyMedium,
                    color = NolaColors.inkMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                field()
            }
            if (value.isNotEmpty()) {
                IconButton(onClick = onClear) {
                    Icon(NolaIcons.Close, stringResource(R.string.notifications_clear_search), Modifier.size(18.dp))
                }
            } else Spacer(Modifier.width(12.dp))
        }
    }
}

/** Lets a row of cards that moves sideways reach the edges of the screen instead of ending at the margin. */
internal fun Modifier.nolaBleed(margin: androidx.compose.ui.unit.Dp): Modifier = layout { measurable, constraints ->
    val side = margin.roundToPx()
    val row = measurable.measure(constraints.copy(maxWidth = constraints.maxWidth + side * 2))
    layout(row.width - side * 2, row.height) { row.place(-side, 0) }
}

/** Such a row that is built at once. */
@Composable
internal fun Modifier.nolaSideScroll(margin: androidx.compose.ui.unit.Dp): Modifier =
    nolaBleed(margin).fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = margin)

/** A filter below a tab strip: plain capsules, so two full strips never stack. */
@Composable
internal fun <T> NolaFilterBar(
    items: List<T>, selected: T, title: @Composable (T) -> String, tag: (T) -> String,
    modifier: Modifier = Modifier, count: (T) -> Int = { 0 }, onSelect: (T) -> Unit,
) {
    Row(modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).selectableGroup(), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        items.forEach { item ->
            val chosen = item == selected
            Box(
                Modifier.testTag(tag(item)).heightIn(min = NolaSize.rowCompact)
                    .selectable(chosen, interactionSource = null, indication = null, role = Role.Tab) { if (!chosen) onSelect(item) },
                contentAlignment = Alignment.Center,
            ) {
                Row(
                    Modifier.clip(CircleShape).background(if (chosen) NolaColors.segmentTrack else Color.Transparent).padding(horizontal = 14.dp, vertical = 7.dp),
                    horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(title(item), style = MaterialTheme.typography.labelLarge,
                        color = if (chosen) MaterialTheme.colorScheme.onSurface else NolaColors.inkMuted)
                    if (count(item) > 0) Text(count(item).toString(), style = MaterialTheme.typography.labelSmall.tabular, color = NolaColors.warning)
                }
            }
        }
    }
}

/** One indicator for the whole row. Equal columns stay equal where possible.
 * Short labels lend room to longer translations before any text wraps. */
@Composable
internal fun <T> NolaSlidingTabs(
    items: List<T>, selected: T, title: @Composable (T) -> String, tag: (T) -> String,
    modifier: Modifier = Modifier, count: (T) -> Int = { 0 }, enabled: Boolean = true, onSelect: (T) -> Unit,
) {
    if (items.isEmpty()) return
    val labels = items.map { title(it) }
    val counts = items.map(count)
    val typography = MaterialTheme.typography
    val labelStyle = (if (items.size > 3) typography.labelMedium else typography.labelLarge)
        .copy(fontWeight = FontWeight.SemiBold)
    val countStyle = typography.labelSmall.tabular
    val fill = NolaColors.segmentSelected
    val rim = NolaColors.hairlineBorder
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val natural = remember(labels, counts, measurer, labelStyle, countStyle, density) {
        labels.mapIndexed { i, text ->
            val labelWidth = measurer.measure(text, labelStyle, softWrap = false).size.width
            val badge = if (counts[i] > 0) measurer.measure(counts[i].toString(), countStyle).size.width +
                with(density) { 4.dp.roundToPx() } else 0
            (labelWidth + badge + with(density) { 16.dp.roundToPx() }).toFloat()
        }
    }
    BoxWithConstraints(
        modifier.fillMaxWidth().clip(CircleShape).background(NolaColors.segmentTrack).padding(horizontal = NolaSpacing.xs),
    ) {
        val weights = remember(constraints.maxWidth, natural, density) {
            val equal = constraints.maxWidth.toFloat() / items.size
            val minSlot = minOf(equal, with(density) { NolaSize.rowCompact.toPx() })
            if (natural.all { it <= equal } || minSlot >= equal) {
                List(items.size) { 1f }
            } else {
                // Only divide space above the minimum target. Proportional
                // scaling of the entire row would shrink the shortest tab.
                val extra = natural.map { (it - minSlot).coerceAtLeast(0f) }
                val available = constraints.maxWidth - minSlot * items.size
                val requested = extra.sum()
                if (requested > available) extra.map { minSlot + it * (available / requested) }
                else extra.map { minSlot + it + (available - requested) / items.size }
            }
        }
        val selectedIndex = items.indexOf(selected).coerceAtLeast(0)
        val total = weights.sum()
        val start = animateFloatAsState(
            weights.take(selectedIndex).sum() / total, nolaTween(NolaMotion.slow), label = "tab-start",
        )
        val fraction = animateFloatAsState(
            weights[selectedIndex] / total, nolaTween(NolaMotion.slow), label = "tab-width",
        )
        Row(
            Modifier.fillMaxWidth().height(IntrinsicSize.Min).selectableGroup().drawBehind {
                val width = size.width * fraction.value
                val offset = size.width * start.value
                // The indicator is inset, while each tab stays touchable over the full height.
                val inset = NolaSpacing.xs.toPx()
                val left = Offset(if (layoutDirection == LayoutDirection.Rtl) size.width - width - offset else offset, inset)
                val slot = Size(width, size.height - inset * 2)
                val radius = CornerRadius(slot.minDimension / 2)
                drawRoundRect(fill, left, slot, radius)
                drawRoundRect(rim, left, slot, radius, style = Stroke(0.5.dp.toPx()))
            },
        ) {
            items.forEachIndexed { index, item ->
                val chosen = item == selected
                Row(
                    Modifier.weight(weights[index]).fillMaxHeight().testTag(tag(item)).clip(CircleShape)
                        .selectable(selected = chosen, enabled = enabled, role = Role.Tab) { if (!chosen) onSelect(item) }
                        .heightIn(min = NolaSize.rowCompact)
                        .padding(horizontal = 6.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
                ) {
                    Text(
                        labels[index], modifier = Modifier.weight(1f, fill = false),
                        textAlign = TextAlign.Center, style = labelStyle,
                        color = if (chosen) MaterialTheme.colorScheme.onSurface else NolaColors.inkMuted,
                    )
                    if (counts[index] > 0) Text(counts[index].toString(), style = countStyle, color = NolaColors.warning)
                }
            }
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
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
                    Icon(Icons.Filled.Close, stringResource(R.string.notifications_clear_search), Modifier.size(18.dp))
                }
            } else Spacer(Modifier.width(12.dp))
        }
    }
}

/** Equal-width segments. Move one indicator in the draw pass, so its
 * position follows the actual row size even on a resize or interrupted tap. */
@Composable
internal fun <T> NolaSlidingTabs(
    items: List<T>, selected: T, title: @Composable (T) -> String, tag: (T) -> String,
    modifier: Modifier = Modifier, count: (T) -> Int = { 0 }, onSelect: (T) -> Unit,
) {
    val position = animateFloatAsState(
        targetValue = items.indexOf(selected).coerceAtLeast(0).toFloat(),
        animationSpec = nolaTween(NolaMotion.slow), label = "section-selection",
    )
    val fill = NolaColors.segmentSelected
    val rim = NolaColors.hairlineBorder
    Row(
        modifier.fillMaxWidth().clip(CircleShape).background(NolaColors.segmentTrack)
            .padding(3.dp).height(IntrinsicSize.Min).selectableGroup()
            .drawBehind {
                if (items.isEmpty()) return@drawBehind
                val width = size.width / items.size
                val index = if (layoutDirection == LayoutDirection.Rtl) items.lastIndex - position.value else position.value
                val left = Offset(index * width, 0f)
                val slot = Size(width, size.height)
                val radius = CornerRadius(slot.minDimension / 2)
                drawRoundRect(fill, left, slot, radius)
                drawRoundRect(rim, left, slot, radius, style = Stroke(0.5.dp.toPx()))
            },
    ) {
        items.forEach { item ->
            NolaListTab(
                label = title(item), selected = item == selected, onSelect = { onSelect(item) },
                modifier = Modifier.testTag(tag(item)), sliding = true, count = count(item),
            )
        }
    }
}

@Composable
internal fun NolaListTabs(modifier: Modifier = Modifier, content: @Composable RowScope.() -> Unit) {
    Row(
        modifier
            .fillMaxWidth()
            .padding(top = 6.dp)
            .clip(CircleShape)
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f), CircleShape)
            .border(0.75.dp, NolaColors.hairlineBorder, CircleShape)
            .padding(3.dp)
            .height(IntrinsicSize.Min)
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        content = content,
    )
}

@Composable
internal fun RowScope.NolaListTab(
    label: String,
    selected: Boolean,
    onSelect: () -> Unit,
    count: Int = 0,
    modifier: Modifier = Modifier,
    tabWeight: Float = 1f,
    sliding: Boolean = false,
) {
    val activeBg = if (selected && !sliding) MaterialTheme.colorScheme.surface else Color.Transparent
    val activeBorder = if (selected && !sliding) NolaColors.hairlineBorder else Color.Transparent
    Box(
        modifier
            .weight(tabWeight)
            .fillMaxHeight()
            .clip(CircleShape)
            .background(activeBg, CircleShape)
            .border(0.75.dp, activeBorder, CircleShape)
            .selectable(selected = selected, role = Role.Tab, onClick = onSelect)
            .sizeIn(minWidth = 48.dp, minHeight = if (sliding) NolaSize.rowCompact else 36.dp),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            Modifier.padding(horizontal = 8.dp, vertical = 7.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = label,
                modifier = Modifier.weight(1f, fill = false),
                textAlign = TextAlign.Center,
                maxLines = if (sliding) Int.MAX_VALUE else 2,
                overflow = TextOverflow.Ellipsis,
                style = if (sliding) MaterialTheme.typography.labelLarge else MaterialTheme.typography.labelMedium,
                fontWeight = if (selected || sliding) FontWeight.SemiBold else FontWeight.Medium,
                color = if (selected) MaterialTheme.colorScheme.onSurface else NolaColors.inkMuted,
            )
            if (count > 0) Text(count.toString(), style = MaterialTheme.typography.labelSmall.tabular, color = NolaColors.warning)
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.nola.ui.theme.NolaIcons
import com.nola.ui.theme.nolaSurface

/** One panel of rows, as in the Mac settings: a quiet label above, hairlines between. */
@Composable
internal fun NolaGroup(title: String? = null, modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Column(modifier.fillMaxWidth()) {
        if (!title.isNullOrBlank()) Text(
            title, Modifier.padding(start = NolaSpacing.xs, bottom = 6.dp).semantics { heading() },
            style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Column(Modifier.fillMaxWidth().nolaSurface(radius = NolaRadius.panel, border = Color.Transparent), content = content)
    }
}

/** The same panel for rows of a lazy list, which cannot share one container. */
@Composable
internal fun Modifier.nolaGroupItem(first: Boolean, last: Boolean): Modifier {
    val top = if (first) NolaRadius.panel else 0.dp
    val bottom = if (last) NolaRadius.panel else 0.dp
    return fillMaxWidth().clip(RoundedCornerShape(top, top, bottom, bottom)).background(MaterialTheme.colorScheme.surface)
}

/** `inset` lines the hairline up with the text that follows a leading icon or avatar. */
@Composable
internal fun NolaGroupDivider(inset: Dp = NolaSpacing.lg) =
    HorizontalDivider(Modifier.padding(start = inset), thickness = 0.5.dp, color = NolaColors.hairlineBorder)

/** A setting that is on or off. The whole row is the target; `inset` is 0 outside a group. */
@Composable
internal fun NolaToggleRow(
    label: String, checked: Boolean, onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier, detail: String? = null, enabled: Boolean = true, inset: Dp = NolaSpacing.lg,
) {
    val haptics = rememberNolaHaptics()
    Row(
        modifier.fillMaxWidth()
            .toggleable(checked, enabled, Role.Switch) { haptics.selection(); onCheckedChange(it) }
            .heightIn(min = if (detail == null) NolaSize.rowCompact else NolaSize.rowStandard)
            .padding(horizontal = inset, vertical = NolaSpacing.sm),
        horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md), verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(label, style = MaterialTheme.typography.bodyMedium)
            detail?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        NolaSwitch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}

/** A label and the value in use. Tapping it opens a picker, a page, or `menu`. */
@Composable
internal fun NolaValueRow(
    label: String, value: String, onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true,
    detail: String? = null, icon: ImageVector? = null, valueColor: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    opensPage: Boolean = false, menu: (@Composable () -> Unit)? = null,
) {
    Row(
        modifier.fillMaxWidth().clickable(enabled, role = if (opensPage) Role.Button else Role.DropdownList, onClick = onClick)
            .heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
    ) {
        if (icon != null) Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurface)
        Column(Modifier.weight(1f)) {
            Text(label, style = MaterialTheme.typography.bodyMedium)
            if (!detail.isNullOrBlank()) Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Box {
            val valueMaxWidth = if (com.nola.ui.adaptive.LocalFoldableWindowState.current.isNarrowCover) 128.dp else 180.dp
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    value, Modifier.widthIn(max = valueMaxWidth), style = MaterialTheme.typography.bodyMedium, color = valueColor,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.End,
                )
                Icon(if (opensPage) NolaIcons.Chevron else NolaIcons.ChevronDown, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            menu?.invoke()
        }
    }
}

/** A setting with a fixed set of values: the label, the value in use, and a menu. */
@Composable
internal fun <T> NolaChoiceRow(
    label: String, selected: T, choices: List<Pair<T, String>>, onSelect: (T) -> Unit,
    modifier: Modifier = Modifier, enabled: Boolean = true, optionTag: ((T) -> String)? = null,
    detail: String? = null, icon: ImageVector? = null, placeholder: String = "", onOpen: () -> Unit = {},
    optionEnabled: (T) -> Boolean = { true },
) {
    var expanded by remember { mutableStateOf(false) }
    val haptics = rememberNolaHaptics()
    NolaValueRow(
        label, choices.firstOrNull { it.first == selected }?.second ?: placeholder, { onOpen(); expanded = true },
        modifier, enabled, detail, icon,
    ) {
        DropdownMenu(
            expanded, onDismissRequest = { expanded = false }, modifier = Modifier.heightIn(max = 360.dp),
            shape = MaterialTheme.shapes.small, containerColor = NolaDialogTokens.containerColor,
        ) {
            choices.forEach { (value, text) ->
                DropdownMenuItem(
                    text = { Text(text, style = MaterialTheme.typography.bodyMedium, fontWeight = if (value == selected) FontWeight.Medium else null) },
                    trailingIcon = { if (value == selected) Icon(NolaIcons.Check, null, Modifier.size(16.dp)) },
                    modifier = optionTag?.let { Modifier.testTag(it(value)) } ?: Modifier,
                    enabled = optionEnabled(value),
                    onClick = {
                        expanded = false
                        if (value != selected) { haptics.selection(); onSelect(value) }
                    },
                )
            }
        }
    }
}

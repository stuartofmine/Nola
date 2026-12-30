// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import com.nola.core.ChangeList
import com.nola.core.ChangedFile
import com.nola.ui.components.CodeDirection
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.tabular
import com.nola.ui.theme.NolaIcons

/** What the reader opened and closed. Few files start open, a long list starts as an overview. */
@Stable
internal class OpenedChanges {
    private val chosen = mutableStateMapOf<String, Boolean>()
    fun isOpen(id: String, few: Boolean) = chosen[id] ?: few
    fun toggle(id: String, few: Boolean) { chosen[id] = !isOpen(id, few) }
}

/** Changed files as rows. A row opens its changes below itself. */
internal fun LazyListScope.changedFiles(groups: List<ChangeList.Group>, opened: OpenedChanges) {
    val few = groups.sumOf { it.files.size } <= 3
    groups.forEach { group ->
        if (group.label.isNotBlank()) item(key = "group:${group.id}", contentType = "group") {
            Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 4.dp).semantics(mergeDescendants = true) { heading() }) {
                val style = MaterialTheme.typography.labelMedium.tabular
                Text(group.label, Modifier.weight(1f).alignByBaseline(), style = style, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(group.files.size.toString(), Modifier.alignByBaseline(), style = style, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        group.files.forEachIndexed { index, file ->
            val open = opened.isOpen(file.id, few)
            item(key = file.id, contentType = "file") {
                if (index > 0) HorizontalDivider(Modifier.padding(start = 20.dp), thickness = 0.5.dp, color = NolaColors.hairlineBorder)
                FileRow(file, open) { opened.toggle(file.id, few) }
            }
            if (open) items(changeBlocks(file), key = { "${file.id}#${it.first}" }, contentType = { "lines" }) { (_, text) ->
                if (text == null) Text(
                    listOfNotNull(file.from?.let { "$it → ${file.path}." }, file.note).joinToString(" "),
                    Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                ) else DiffText(text)
            }
        }
    }
}

/** One text cannot be taller than a layout allows, so a long change is drawn in parts. */
private const val BLOCK_LINES = 800

private fun changeBlocks(file: ChangedFile): List<Pair<Int, String?>> {
    val start = if (file.patch.startsWith("@@")) 0 else file.patch.indexOf("\n@@").let { if (it < 0) return listOf(0 to null) else it + 1 }
    return diffBlocks(file.patch.substring(start))
}

internal fun diffBlocks(text: String): List<Pair<Int, String>> =
    text.trimEnd('\n', '\r').lineSequence().chunked(BLOCK_LINES).mapIndexed { index, lines -> index to lines.joinToString("\n") }.toList()

@Composable
private fun FileRow(file: ChangedFile, open: Boolean, onClick: () -> Unit) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onClick).semantics { stateDescription = file.state }
            .heightIn(min = 52.dp).padding(horizontal = 20.dp, vertical = 7.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        val tone = when (file.tone) {
            "added" -> NolaColors.success
            "modified" -> NolaColors.warning
            "renamed" -> NolaColors.info
            "deleted", "conflicted" -> MaterialTheme.colorScheme.error
            else -> muted
        }
        Box(Modifier.size(22.dp).background(tone.copy(alpha = 0.13f), RoundedCornerShape(NolaRadius.xs)), contentAlignment = Alignment.Center) {
            Text(file.mark, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = tone)
        }
        Column(Modifier.weight(1f)) {
            Text(file.name, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (file.folder.isNotBlank()) Text(file.folder, style = MaterialTheme.typography.labelSmall, color = muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        LineCounts(file.added, file.removed)
        val turn by animateFloatAsState(if (open) 180f else 0f, label = "changes")
        Icon(NolaIcons.ChevronDown, null, Modifier.size(14.dp).rotate(turn), tint = muted)
    }
}

@Composable
internal fun LineCounts(added: Int, removed: Int, modifier: Modifier = Modifier) {
    if (added + removed == 0) return
    Text(buildAnnotatedString {
        if (added > 0) withStyle(SpanStyle(color = NolaColors.success)) { append("+$added") }
        if (added > 0 && removed > 0) append(" ")
        if (removed > 0) withStyle(SpanStyle(color = MaterialTheme.colorScheme.error)) { append("−$removed") }
    }, modifier, style = MaterialTheme.typography.labelMedium.tabular)
}

/** Lines of a change. Long lines scroll sideways, so that the columns of code stay readable on a phone. */
@Composable
internal fun DiffText(text: String) {
    val added = NolaColors.success
    val removed = MaterialTheme.colorScheme.error
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    // A line with a color of its own, from its first character to the next line.
    val bands = remember(text, added, removed, muted) {
        text.lineSequence().map {
            when (it.firstOrNull()) { '+' -> added; '-' -> removed; '@' -> muted; else -> Color.Unspecified }
        }.toList()
    }
    val shown = remember(text, muted) {
        buildAnnotatedString {
            text.lineSequence().forEachIndexed { index, line ->
                if (index > 0) append('\n')
                if (line.startsWith("@@") || line.startsWith("\\")) withStyle(SpanStyle(color = muted)) { append(line) } else append(line)
            }
        }
    }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    CodeDirection {
        Box(
            Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f)).drawBehind {
                val lines = layout ?: return@drawBehind
                for (line in 0 until minOf(lines.lineCount, bands.size)) {
                    val band = bands[line].takeIf { it != Color.Unspecified } ?: continue
                    val top = lines.getLineTop(line)
                    drawRect(band.copy(alpha = if (band == muted) 0.08f else 0.12f), Offset(0f, top), Size(size.width, lines.getLineBottom(line) - top))
                }
            }.horizontalScroll(rememberScrollState()),
        ) {
            SelectionContainer {
                Text(shown, Modifier.padding(horizontal = 20.dp), style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace,
                    softWrap = false, onTextLayout = { layout = it })
            }
        }
    }
}

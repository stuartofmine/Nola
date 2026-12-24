// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.components

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.core.AndroidConversationDataTools
import com.nola.domain.model.ANDROID_HEALTH_DATA_SOURCE_ID
import kotlinx.serialization.json.*

private enum class AccessMode(val title: Int) {
    Global(R.string.bot_caps_inherit), Custom(R.string.bot_caps_custom), Off(R.string.bot_caps_off)
}

private data class Choice(val id: String, val name: String, val available: Boolean)

@Composable
internal fun BotCapabilitiesEditor(value: JsonObject, change: (JsonObject) -> Unit, load: suspend () -> JsonObject) {
    var open by remember { mutableStateOf<String?>(null) }
    var catalog by remember { mutableStateOf<JsonObject?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    var failed by remember { mutableStateOf(false) }
    LaunchedEffect(open != null, retry) {
        if (open == null || catalog != null) return@LaunchedEffect
        failed = false
        try {
            catalog = load()
        } catch (cancel: kotlinx.coroutines.CancellationException) {
            throw cancel
        } catch (_: Exception) {
            failed = true
        }
    }
    val deviceLabels = mapOf(
        AndroidConversationDataTools.CONTACTS to stringResource(R.string.notifications_source_contact),
        AndroidConversationDataTools.CALENDARS to stringResource(R.string.chat_calendar_events),
        AndroidConversationDataTools.REMINDERS to stringResource(R.string.chat_calendar_reminders),
        ANDROID_HEALTH_DATA_SOURCE_ID to stringResource(R.string.data_sources_health_title)
    )
    val categories = listOf("mcp" to "MCP", "data_sources" to stringResource(R.string.bot_caps_sources),
        "skills" to stringResource(R.string.bot_caps_skills))
    Column(Modifier.fillMaxWidth().animateContentSize()) {
        Text(stringResource(R.string.bot_caps_title), style = MaterialTheme.typography.titleMedium)
        categories.forEach { (kind, title) ->
            key(kind) {
                BotCapabilityRow(kind, title, open == kind, value, change, catalog, deviceLabels, failed,
                    retry = { retry++ }, toggle = { open = if (open == kind) null else kind })
            }
        }
        Text(stringResource(R.string.bot_caps_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BotCapabilityRow(
    kind: String, title: String, expanded: Boolean,
    value: JsonObject, change: (JsonObject) -> Unit,
    catalog: JsonObject?, deviceLabels: Map<String, String>,
    failed: Boolean, retry: () -> Unit, toggle: () -> Unit
) {
    val ids = (value[kind] as? JsonArray)?.map { it.jsonPrimitive.content }
    var remembered by remember { mutableStateOf(emptyList<String>()) }
    var custom by remember { mutableStateOf(false) }
    val mode = when {
        ids == null -> AccessMode.Global
        ids.isEmpty() && !custom -> AccessMode.Off
        else -> AccessMode.Custom
    }
    fun update(next: List<String>?) {
        change(JsonObject(value + (kind to (next?.let { JsonArray(it.map(::JsonPrimitive)) } ?: JsonNull))))
    }
    val rotation by animateFloatAsState(if (expanded) 180f else 0f, label = "expand")
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable {
        toggle()
    }, verticalAlignment = Alignment.CenterVertically) {
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
        Text(stringResource(mode.title) + if (mode == AccessMode.Custom) " · ${ids.orEmpty().size}" else "",
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Icon(Icons.Default.ExpandMore, null, Modifier.rotate(rotation))
    }
    if (!expanded) return
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        AccessMode.entries.forEach { next ->
            FilterChip(
                selected = mode == next, label = { Text(stringResource(next.title)) },
                shape = CircleShape, colors = nolaChoiceChipColors(), border = nolaChoiceChipBorder(selected = mode == next),
                onClick = {
                    if (mode == AccessMode.Custom) remembered = ids.orEmpty()
                    custom = next == AccessMode.Custom
                    update(when (next) {
                        AccessMode.Global -> null
                        AccessMode.Off -> emptyList()
                        AccessMode.Custom -> remembered
                    })
                }
            )
        }
    }
    if (mode != AccessMode.Custom) return
    val selected = ids.orEmpty().toSet()
    val rows = remember(catalog, kind, selected, deviceLabels) {
        val available = catalog?.get(kind)?.jsonArray.orEmpty().map {
            val item = it.jsonObject
            val id = item.getValue("id").jsonPrimitive.content
            val label = if (kind == "data_sources") deviceLabels[id] else null
            Choice(id, label ?: item.getValue("name").jsonPrimitive.content, item.getValue("available").jsonPrimitive.boolean)
        }
        available + (selected - available.map { it.id }.toSet()).map { Choice(it, it, false) }
    }
    when {
        failed -> TextButton(onClick = retry) { Text(stringResource(R.string.bot_caps_retry)) }
        catalog == null -> CircularProgressIndicator(Modifier.size(24.dp))
        else -> {
            var query by remember { mutableStateOf("") }
            if (rows.size > 5 || query.isNotEmpty()) {
                OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth(), singleLine = true,
                    placeholder = { Text(stringResource(R.string.bot_caps_search)) })
            }
            val visible = rows.filter { it.name.contains(query, true) || it.id.contains(query, true) }
            if (visible.isEmpty()) Text(stringResource(R.string.bot_caps_empty))
            LazyColumn(Modifier.fillMaxWidth().heightIn(max = 240.dp)) {
                items(visible, key = { it.id }) { item ->
                    val checked = item.id in selected
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(enabled = checked || item.available) {
                        custom = true
                        update((if (checked) selected - item.id else selected + item.id).toList())
                    }, verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked, null, enabled = checked || item.available)
                        Text(item.name, Modifier.weight(1f).padding(horizontal = 8.dp), maxLines = 2, overflow = TextOverflow.Ellipsis)
                        if (!item.available) Text(stringResource(R.string.bot_caps_unavailable), style = MaterialTheme.typography.labelSmall)
                    }
                }
            }
        }
    }
    if (selected.isEmpty()) Text(stringResource(R.string.bot_caps_none), style = MaterialTheme.typography.bodySmall)
}

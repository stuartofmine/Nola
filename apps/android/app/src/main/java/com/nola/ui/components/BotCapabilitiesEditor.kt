// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.core.AndroidConversationDataTools
import com.nola.data.repository.expertRoleText
import com.nola.domain.model.ANDROID_HEALTH_DATA_SOURCE_ID
import com.nola.ui.theme.NolaIcons
import kotlinx.serialization.json.*

private enum class AccessMode(val title: Int) {
    Global(R.string.bot_caps_inherit), Custom(R.string.bot_caps_custom), Off(R.string.bot_caps_off)
}

private data class Choice(val id: String, val name: String, val available: Boolean, val detail: String = "")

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
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
        NolaGroup(stringResource(R.string.bot_caps_title), Modifier.animateContentSize()) {
            categories.forEachIndexed { index, (kind, title) ->
                if (index > 0) NolaGroupDivider()
                key(kind) {
                    BotCapabilityRow(kind, title, open == kind, value, change, catalog, deviceLabels, failed,
                        retry = { retry++ }, toggle = { open = if (open == kind) null else kind })
                }
            }
        }
        Text(stringResource(R.string.bot_caps_hint), Modifier.padding(horizontal = NolaSpacing.lg),
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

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
    Row(Modifier.fillMaxWidth().heightIn(min = NolaSize.rowStandard).clickable {
        toggle()
    }.padding(horizontal = NolaSpacing.lg), verticalAlignment = Alignment.CenterVertically) {
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        Text(stringResource(mode.title) + if (mode == AccessMode.Custom) " · ${ids.orEmpty().size}" else "",
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Icon(NolaIcons.ChevronDown, null, Modifier.padding(start = NolaSpacing.sm).size(14.dp).rotate(rotation), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (!expanded) return
    Column(Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg).padding(bottom = NolaSpacing.sm)) {
        BotCapabilityChoices(kind, mode, ids, catalog, deviceLabels, failed, retry,
            select = { next ->
                if (mode == AccessMode.Custom) remembered = ids.orEmpty()
                custom = next == AccessMode.Custom
                update(when (next) {
                    AccessMode.Global -> null
                    AccessMode.Off -> emptyList()
                    AccessMode.Custom -> remembered
                })
            },
            pick = { custom = true; update(it) })
    }
}

@Composable
private fun BotCapabilityChoices(
    kind: String, mode: AccessMode, ids: List<String>?, catalog: JsonObject?,
    deviceLabels: Map<String, String>, failed: Boolean, retry: () -> Unit,
    select: (AccessMode) -> Unit, pick: (List<String>) -> Unit,
) {
    NolaSlidingTabs(AccessMode.entries.toList(), mode, { stringResource(it.title) }, { "bot.access.$kind.${it.name}" }, onSelect = select)
    if (mode != AccessMode.Custom) return
    val selected = ids.orEmpty().toSet()
    val language = LocalConfiguration.current.locales[0].toLanguageTag()
    val rows = remember(catalog, kind, selected, deviceLabels, language) {
        val available = catalog?.get(kind)?.jsonArray.orEmpty().map {
            val item = it.jsonObject
            val id = item.getValue("id").jsonPrimitive.content
            val name = item.getValue("name").jsonPrimitive.content
            // Core sends the texts of a built-in Skill in every language.
            fun shown(field: String) = ((item["localized"] as? JsonObject)?.get(field) as? JsonObject)?.let { copy -> expertRoleText(copy.mapValues { it.value.jsonPrimitive.content }, language) }
            Choice(id, deviceLabels[id].takeIf { kind == "data_sources" } ?: shown("display_name") ?: name,
                item.getValue("available").jsonPrimitive.boolean, shown("summary") ?: item["summary"]?.jsonPrimitive?.contentOrNull.orEmpty())
        }
        available + (selected - available.map { it.id }.toSet()).map { Choice(it, it, false) }
    }
    when {
        failed -> TextButton(onClick = retry) { Text(stringResource(R.string.bot_caps_retry)) }
        catalog == null -> CircularProgressIndicator(Modifier.size(24.dp))
        else -> {
            var query by remember { mutableStateOf("") }
            if (rows.size > 5 || query.isNotEmpty()) {
                NolaTextField(query, { query = it }, Modifier.fillMaxWidth(), singleLine = true,
                    placeholder = { Text(stringResource(R.string.bot_caps_search)) })
            }
            val visible = rows.filter { it.name.contains(query, true) || it.id.contains(query, true) }
            if (visible.isEmpty()) Text(stringResource(R.string.bot_caps_empty), Modifier.padding(top = NolaSpacing.md), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            LazyColumn(Modifier.fillMaxWidth().heightIn(max = 240.dp)) {
                items(visible, key = { it.id }) { item ->
                    val checked = item.id in selected
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(enabled = checked || item.available) {
                        pick((if (checked) selected - item.id else selected + item.id).toList())
                    }, verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked, null, enabled = checked || item.available, colors = nolaCheckboxColors())
                        Column(Modifier.weight(1f).padding(horizontal = 8.dp, vertical = 6.dp)) {
                            Text(item.name, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            if (item.detail.isNotBlank()) Text(item.detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        if (!item.available) Text(stringResource(R.string.bot_caps_unavailable), style = MaterialTheme.typography.labelSmall)
                    }
                }
            }
        }
    }
    if (selected.isEmpty()) Text(stringResource(R.string.bot_caps_none), Modifier.padding(top = NolaSpacing.xs), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

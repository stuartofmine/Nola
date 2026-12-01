package com.nola.ui.screen.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.nola.R
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

internal data class ConversationAccessSource(val id: String, val name: String, val selected: Boolean, val available: Boolean, val reason: String?)

private val accessLabels = listOf(
    "web" to R.string.chat_host_tool_name_web_search,
    "memory" to R.string.chat_answer_source_memory,
    "files" to R.string.chat_hybrid_files,
    "clipboard" to R.string.chat_hybrid_clipboard,
    "location" to R.string.chat_hybrid_location,
    "calendar" to R.string.chat_hybrid_calendar,
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ConversationAccessSheet(
    remote: Boolean,
    agentMode: Boolean,
    supportsTools: Boolean,
    openModels: () -> Unit,
    load: suspend () -> Set<String>,
    change: suspend (String, Boolean) -> Set<String>,
    loadSources: suspend () -> List<ConversationAccessSource>,
    changeSource: suspend (String, Boolean) -> List<ConversationAccessSource>,
    openDataSources: () -> Unit,
    openSettings: () -> Unit,
    openHost: () -> Unit,
    dismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var blocked by remember(remote) { mutableStateOf<Set<String>?>(null) }
    var failed by remember(remote) { mutableStateOf(false) }
    var sources by remember(remote) { mutableStateOf(emptyList<ConversationAccessSource>()) }
    var saving by remember(remote) { mutableStateOf(false) }
    var failedWrite by remember { mutableStateOf<(suspend () -> Unit)?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    LaunchedEffect(remote, attempt) {
        if (!remote) {
            failed = false
            try {
                val groups = load()
                val resolvedSources = loadSources()
                blocked = groups
                sources = resolvedSources
            }
            catch (e: CancellationException) { throw e }
            catch (_: Exception) { failed = true }
        }
    }
    ModalBottomSheet(onDismissRequest = dismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 24.dp)) {
            Text(stringResource(R.string.chat_access_title), style = MaterialTheme.typography.titleLarge)
            Spacer(Modifier.height(12.dp))
            if (remote) {
                Text(stringResource(R.string.chat_access_host))
                TextButton(onClick = openHost) { Text(stringResource(R.string.models_web_host)) }
            } else {
                if (!agentMode || !supportsTools) {
                    Text(stringResource(R.string.chat_access_prerequisites), style = MaterialTheme.typography.bodySmall)
                    if (!agentMode) TextButton(onClick = openSettings) { Text(stringResource(R.string.settings_agent_mode)) }
                    if (!supportsTools) TextButton(onClick = openModels) { Text(stringResource(R.string.models_title)) }
                }
                fun persist(update: suspend () -> Unit) {
                    if (saving) return
                    saving = true
                    failed = false
                    scope.launch {
                        try { update(); failedWrite = null }
                        catch (e: CancellationException) { throw e }
                        catch (_: Exception) { failedWrite = update; failed = true }
                        finally { saving = false }
                    }
                }
                if (failed) {
                    Text(stringResource(R.string.chat_access_failure), color = MaterialTheme.colorScheme.error)
                    TextButton(enabled = !saving, onClick = {
                        val retry = failedWrite
                        if (retry != null) persist(retry) else attempt++
                    }) { Text(stringResource(R.string.common_retry)) }
                }
                val current = blocked
                if (current == null && !failed) CircularProgressIndicator(Modifier.size(24.dp))
                if (current != null) {
                    Text(stringResource(R.string.chat_access_tools), style = MaterialTheme.typography.titleSmall)
                    accessLabels.forEach { (group, label) ->
                        AccessSwitchRow("chat.access.$group", stringResource(label), group !in current, !saving) { value ->
                            persist {
                                blocked = change(group, value)
                                sources = emptyList()
                                sources = loadSources()
                            }
                        }
                    }
                    Spacer(Modifier.height(8.dp))
                    HorizontalDivider()
                    Row(Modifier.fillMaxWidth().clickable(onClick = openDataSources)
                        .heightIn(min = 52.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(stringResource(R.string.chat_access_sources), style = MaterialTheme.typography.titleSmall)
                    }
                    if (sources.isNotEmpty()) {
                        sources.forEach { source ->
                            val detail = when (source.reason) {
                                "conversation_access_denied" -> stringResource(R.string.chat_access_source_restricted)
                                "cloud_disclosure_denied" -> stringResource(R.string.data_sources_cloud_local_only)
                                "authorization_unavailable" -> stringResource(R.string.data_sources_status_access_needed)
                                "blocked" -> stringResource(R.string.data_sources_policy_blocked_detail)
                                else -> null
                            }
                            AccessSwitchRow("chat.access.source.${source.id}", source.name, source.selected,
                                !saving && source.available, detail) { value -> persist { sources = changeSource(source.id, value) } }
                        }
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
        }
    }
}

@Composable
private fun AccessSwitchRow(tag: String, title: String, checked: Boolean, enabled: Boolean, detail: String? = null, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().testTag(tag).toggleable(value = checked, enabled = enabled, role = Role.Switch,
        onValueChange = change).heightIn(min = 52.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title)
            detail?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        Switch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}

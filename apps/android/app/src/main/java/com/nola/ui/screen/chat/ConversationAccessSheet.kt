package com.nola.ui.screen.chat

import com.nola.ui.components.NolaToggleRow
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.rememberPermissionStrings
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

internal data class ConversationAccessSource(
    val id: String, val name: String, val selected: Boolean, val available: Boolean, val reason: String?,
    val restrictedAction: RestrictedSourceAction? = null,
)

private data class ConversationAccessCacheEntry(
    val blocked: Set<String>,
    val sources: List<ConversationAccessSource>,
)

private object ConversationAccessCache {
    private val entries = java.util.concurrent.ConcurrentHashMap<String, ConversationAccessCacheEntry>()
    fun get(key: String): ConversationAccessCacheEntry? = key.takeIf { it.isNotEmpty() }?.let(entries::get)
    fun put(key: String, blocked: Set<String>, sources: List<ConversationAccessSource>) {
        if (key.isEmpty()) return
        if (entries.size > 64) entries.clear()
        entries[key] = ConversationAccessCacheEntry(blocked, sources)
    }
}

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
    changeSource: suspend (String, Boolean?) -> List<ConversationAccessSource>,
    openDataSources: () -> Unit,
    openSettings: () -> Unit,
    openHost: () -> Unit,
    dismiss: () -> Unit,
    cacheKey: String = "",
    shareSources: Boolean = false,
) {
    val scope = rememberCoroutineScope()
    val cached = remember(cacheKey, remote, shareSources) { if (remote) null else ConversationAccessCache.get(cacheKey) }
    var blocked by remember(cacheKey, remote, shareSources) { mutableStateOf<Set<String>?>(cached?.blocked) }
    var failed by remember(cacheKey, remote, shareSources) { mutableStateOf(false) }
    var sources by remember(cacheKey, remote, shareSources) { mutableStateOf(cached?.sources.orEmpty()) }
    var saving by remember(cacheKey, remote, shareSources) { mutableStateOf(false) }
    var failedWrite by remember(cacheKey, remote, shareSources) { mutableStateOf<(suspend () -> Unit)?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    LaunchedEffect(cacheKey, remote, shareSources, attempt) {
        if (!remote || shareSources) {
            failed = false
            try {
                val groups = if (remote) emptySet() else load()
                val resolvedSources = loadSources()
                blocked = groups
                sources = resolvedSources
                if (!remote) ConversationAccessCache.put(cacheKey, groups, resolvedSources)
            }
            catch (e: CancellationException) { throw e }
            catch (_: Exception) { failed = true }
        }
    }
    com.nola.ui.components.NolaModalBottomSheet(onDismissRequest = dismiss) {
        Column(
            Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Text(
                stringResource(R.string.chat_access_title),
                style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.SemiBold),
            )
            if (remote) {
                Surface(
                    shape = RoundedCornerShape(NolaRadius.card),
                    color = MaterialTheme.colorScheme.surfaceContainerLow,
                    border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
                ) {
                    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(stringResource(if (shareSources) R.string.chat_hybrid_device_tools_hint else R.string.chat_access_host),
                            style = MaterialTheme.typography.bodyMedium)
                        if (!shareSources) {
                            TextButton(onClick = openSettings, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                                Text(stringResource(R.string.chat_hybrid_device_tools), Modifier.weight(1f))
                                com.nola.ui.components.NolaPageChevron()
                            }
                        }
                        TextButton(
                            onClick = openHost,
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("chat.access.manageHost"),
                            contentPadding = PaddingValues(horizontal = 4.dp),
                        ) {
                            Text(stringResource(R.string.chat_manage_host_connection), Modifier.weight(1f))
                            com.nola.ui.components.NolaPageChevron()
                        }
                    }
                }
            }
            if (!remote || shareSources) {
                if (!agentMode || (!remote && !supportsTools)) {
                    Surface(
                        shape = RoundedCornerShape(NolaRadius.card),
                        color = MaterialTheme.colorScheme.surfaceContainerLow,
                        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
                    ) {
                        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(
                                stringResource(R.string.chat_access_prerequisites),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                if (!agentMode) {
                                    FilledTonalButton(
                                        onClick = openSettings,
                                        shape = RoundedCornerShape(NolaRadius.pill),
                                        colors = com.nola.ui.components.nolaOptionButtonColors(),
                                        border = com.nola.ui.components.nolaOptionButtonBorder(),
                                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 6.dp),
                                    ) { Text(stringResource(R.string.settings_agent_mode), style = MaterialTheme.typography.labelMedium) }
                                }
                                if (!remote && !supportsTools) {
                                    FilledTonalButton(
                                        onClick = openModels,
                                        shape = RoundedCornerShape(NolaRadius.pill),
                                        colors = com.nola.ui.components.nolaOptionButtonColors(),
                                        border = com.nola.ui.components.nolaOptionButtonBorder(),
                                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 6.dp),
                                    ) { Text(stringResource(R.string.models_title), style = MaterialTheme.typography.labelMedium) }
                                }
                            }
                        }
                    }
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
                    Surface(
                        shape = RoundedCornerShape(NolaRadius.card),
                        color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.22f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.28f)),
                    ) {
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                stringResource(R.string.chat_access_failure),
                                color = MaterialTheme.colorScheme.error,
                                style = MaterialTheme.typography.bodySmall,
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(enabled = !saving, onClick = {
                                val retry = failedWrite
                                if (retry != null) persist(retry) else attempt++
                            }) { Text(stringResource(R.string.common_retry)) }
                        }
                    }
                }
                val current = blocked
                if (current == null && !failed) {
                    Box(Modifier.fillMaxWidth().padding(vertical = 24.dp), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(Modifier.size(24.dp))
                    }
                }
                if (current != null && !remote) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            stringResource(R.string.chat_access_tools),
                            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Medium),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = 4.dp),
                        )
                        Surface(
                            shape = RoundedCornerShape(NolaRadius.card),
                            color = MaterialTheme.colorScheme.surfaceContainerLow,
                            border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
                        ) {
                            Column(Modifier.fillMaxWidth()) {
                                accessLabels.forEachIndexed { idx, (group, label) ->
                                    AccessSwitchRow("chat.access.$group", stringResource(label), group !in current, !saving) { value ->
                                        persist {
                                            val updatedBlocked = change(group, value)
                                            blocked = updatedBlocked
                                            val updatedSources = loadSources()
                                            sources = updatedSources
                                            ConversationAccessCache.put(cacheKey, updatedBlocked, updatedSources)
                                        }
                                    }
                                    if (idx < accessLabels.lastIndex) {
                                        HorizontalDivider(
                                            modifier = Modifier.padding(horizontal = 16.dp),
                                            thickness = 0.5.dp,
                                            color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
                if (current != null) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .clickable(onClick = openDataSources)
                                .padding(horizontal = 4.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                stringResource(R.string.chat_access_sources),
                                style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Medium),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.weight(1f),
                            )
                            com.nola.ui.components.NolaPageChevron()
                        }
                        if (sources.isNotEmpty()) {
                            Surface(
                                shape = RoundedCornerShape(NolaRadius.card),
                                color = MaterialTheme.colorScheme.surfaceContainerLow,
                                border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
                            ) {
                                Column(Modifier.fillMaxWidth()) {
                                    sources.forEachIndexed { idx, source ->
                                        val detail = when (source.reason) {
                                            "conversation_access_denied" -> stringResource(R.string.chat_access_source_restricted)
                                            "cloud_disclosure_denied" -> rememberPermissionStrings()("dataSources.localOnly")
                                            "device_unavailable" -> stringResource(R.string.data_health_unavailable)
                                            "source_unavailable" -> stringResource(R.string.data_sources_status_unavailable)
                                            "authorization_unavailable" -> stringResource(R.string.data_sources_status_access_needed)
                                            "blocked" -> stringResource(R.string.data_sources_policy_blocked_detail)
                                            else -> null
                                        }
                                        fun updateSource(value: Boolean?) {
                                            persist {
                                                val updatedSources = changeSource(source.id, value)
                                                sources = updatedSources
                                                if (!remote) blocked?.let { ConversationAccessCache.put(cacheKey, it, updatedSources) }
                                            }
                                        }
                                        AccessSwitchRow(
                                            "chat.access.source.${source.id}",
                                            source.name,
                                            source.selected,
                                            !saving && source.available,
                                            detail,
                                        ) { updateSource(it) }
                                        source.restrictedAction?.let { action ->
                                            RestrictedSourceButton(source.id, action, enabled = !saving, change = ::updateSource)
                                        }
                                        if (idx < sources.lastIndex) {
                                            HorizontalDivider(
                                                modifier = Modifier.padding(horizontal = 16.dp),
                                                thickness = 0.5.dp,
                                                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
        }
    }
}

@Composable
internal fun RestrictedSourceButton(
    id: String, action: RestrictedSourceAction, enabled: Boolean = true, change: (Boolean?) -> Unit,
) {
    val revoke = action == RestrictedSourceAction.Revoke
    TextButton(
        onClick = { change(if (revoke) false else null) },
        enabled = enabled,
        modifier = Modifier.padding(horizontal = 8.dp)
            .testTag(if (revoke) "chat.data-source.revoke.$id" else "chat.data-source.restore.$id"),
    ) {
        Text(if (revoke) rememberPermissionStrings()("dataSources.revokeAccess")
            else stringResource(R.string.chat_data_source_restore_default))
    }
}

@Composable
private fun AccessSwitchRow(tag: String, title: String, checked: Boolean, enabled: Boolean, detail: String? = null, change: (Boolean) -> Unit) =
    NolaToggleRow(title, checked, change, Modifier.testTag(tag), detail, enabled)

package com.nola.ui.screen.chat

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.nola.ui.components.NolaMenu
import com.nola.R
import com.nola.data.local.ToolsetDef
import com.nola.ui.screen.intelligence.localizedTitle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

@Composable
internal fun ConversationAccessMenu(
    model: ChatViewModel,
    owner: String?,
    enabled: Boolean,
    expanded: Boolean,
    permissionSaving: Boolean,
    onOpen: () -> Unit,
    permissionIcon: @Composable () -> Unit,
    onDismissRequest: () -> Unit,
    permissionItems: @Composable () -> Unit,
) = androidx.compose.runtime.key(owner) {
    val scope = rememberCoroutineScope()
    var options by remember { mutableStateOf<List<ToolsetDef>>(emptyList()) }
    var ids by remember { mutableStateOf<List<String>>(emptyList()) }
    var showSets by remember(expanded) { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var loaded by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    suspend fun sync(next: List<String>?) {
        if (owner == null) return
        busy = true
        try {
            if (next == null) options = model.availableToolsets()
            ids = model.conversationToolsets(owner, next)
            loaded = true
            failed = false
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { failed = true }
        finally { busy = false }
    }
    LaunchedEffect(owner) { sync(null) }
    LaunchedEffect(expanded) {
        if (expanded && loaded && !busy) sync(null)
    }
    fun save(next: List<String>) {
        scope.launch { sync(next) }
    }
    val selection = ids.mapNotNull { id -> options.firstOrNull { it.id == id }?.localizedTitle() }
    val unavailable = failed || selection.size != ids.size
    val summary = when {
        unavailable -> stringResource(R.string.toolset_ui_unavailable)
        ids.isEmpty() -> stringResource(R.string.toolset_ui_default_set)
        else -> selection.joinToString(" · ")
    }
    TextButton(
        onClick = onOpen,
        enabled = !permissionSaving,
        contentPadding = PaddingValues(horizontal = 6.dp),
        colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant),
        modifier = Modifier.testTag("chat.composer.permissionMode"),
    ) {
        permissionIcon()
        if (owner != null && (loaded || failed)) {
            Text(
                if (unavailable) summary else selection.firstOrNull() ?: summary,
                style = MaterialTheme.typography.labelMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 4.dp).widthIn(max = 84.dp),
            )
            if (ids.size > 1 && !unavailable) {
                Text(" +${ids.size - 1}", style = MaterialTheme.typography.labelMedium)
            }
        }
    }
    NolaMenu(
        expanded = expanded,
        onDismissRequest = onDismissRequest,
        modifier = Modifier.widthIn(max = 296.dp),
    ) {
        permissionItems()
        if (owner != null) {
            HorizontalDivider()
            DropdownMenuItem(
                text = {
                    Column {
                        Text(stringResource(R.string.toolset_ui_sets))
                        Text(if (!loaded && !failed) "…" else summary, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                },
                enabled = enabled && !busy,
                onClick = {
                    if (failed) scope.launch { sync(null) }
                    else showSets = !showSets
                },
                modifier = Modifier.testTag("chat.composer.toolsets"),
            )
            if (showSets && enabled && !failed) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.toolset_ui_inherit)) },
                    leadingIcon = { Checkbox(ids.isEmpty(), onCheckedChange = null) },
                    enabled = !busy,
                    onClick = { save(emptyList()) },
                    modifier = Modifier.testTag("chat.toolsets.inherit"),
                )
                options.forEach { item ->
                    val active = item.id in ids
                    DropdownMenuItem(
                        text = { Text(item.localizedTitle() + if (item.readOnlyOnly) " · " + stringResource(R.string.custom_tools_badge_read_only) else "") },
                        leadingIcon = { Checkbox(active, onCheckedChange = null) },
                        enabled = !busy,
                        onClick = { save(if (active) ids - item.id else ids + item.id) }
                    )
                }
                Text(stringResource(R.string.toolset_ui_strict), Modifier.padding(16.dp), style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

package com.nola.ui.screen.chat

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.local.ToolsetDef
import com.nola.ui.screen.intelligence.localizedTitle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

@Composable
internal fun ConversationToolsets(model: ChatViewModel, owner: String, enabled: Boolean) {
    val scope = rememberCoroutineScope()
    var options by remember { mutableStateOf<List<ToolsetDef>>(emptyList()) }
    var ids by remember { mutableStateOf<List<String>>(emptyList()) }
    var expanded by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    suspend fun sync(next: List<String>?) {
        busy = true
        try {
            if (next == null) options = model.availableToolsets()
            ids = model.conversationToolsets(owner, next)
            failed = false
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { failed = true }
        finally { busy = false }
    }
    LaunchedEffect(owner) { sync(null) }
    fun save(next: List<String>) {
        expanded = false
        scope.launch { sync(next) }
    }
    Box {
        val first = options.firstOrNull { it.id == ids.firstOrNull() }
        val label = when {
            failed -> stringResource(R.string.toolset_ui_unavailable)
            ids.isEmpty() -> stringResource(R.string.toolset_ui_sets)
            first == null -> stringResource(R.string.toolset_ui_unavailable)
            else -> first.localizedTitle() + if (ids.size > 1) " +${ids.size - 1}" else ""
        }
        TextButton(onClick = {
            scope.launch { sync(null); expanded = !failed }
        }, enabled = enabled && !busy, modifier = Modifier.testTag("chat.composer.toolsets").widthIn(max = 132.dp)) {
            Text(label, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            DropdownMenuItem(text = { Text(stringResource(R.string.toolset_ui_inherit)) }, onClick = { save(emptyList()) })
            options.forEach { item ->
                val active = item.id in ids
                DropdownMenuItem(
                    text = { Text(item.localizedTitle() + if (item.readOnlyOnly) " · " + stringResource(R.string.custom_tools_badge_read_only) else "") },
                    leadingIcon = { Checkbox(active, onCheckedChange = null) },
                    onClick = { save(if (active) ids - item.id else ids + item.id) }
                )
            }
        }
    }
}

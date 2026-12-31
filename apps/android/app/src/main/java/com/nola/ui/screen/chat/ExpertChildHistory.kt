// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.repository.ExpertChildConversation
import com.nola.data.repository.ExpertChildConversationPage
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

internal data class ExpertHistoryTarget(val parentId: String, val roomId: String, val sourceIdentity: String, val child: ExpertChildConversation)

/** Lazy observations are disposed with the exact parent row, never shared across Hosts. */
@Composable
internal fun ExpertChildTree(parentId: String, load: suspend (Int) -> ExpertChildConversationPage, onOpen: (ExpertHistoryTarget) -> Unit) {
    var expanded by remember(parentId) { mutableStateOf(false) }
    var page by remember(parentId) { mutableStateOf<ExpertChildConversationPage?>(null) }
    var children by remember(parentId) { mutableStateOf(emptyList<ExpertChildConversation>()) }
    var loading by remember(parentId) { mutableStateOf(false) }
    var failed by remember(parentId) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    fun fetch(reset: Boolean = false) {
        if (loading) return
        val offset = if (reset) 0 else page?.nextOffset ?: if (page == null) 0 else return
        loading = true; failed = false
        scope.launch {
            try {
                val incoming = load(offset).validated(parentId, offset)
                check(reset || incoming.children.none { child -> children.any { it.conversationId == child.conversationId } })
                check(reset || page == null || (incoming.roomId == page?.roomId && incoming.sourceIdentity == page?.sourceIdentity))
                children = if (reset) incoming.children else children + incoming.children; page = incoming
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { failed = true }
            finally { loading = false }
        }
    }
    Column(Modifier.fillMaxWidth().padding(start = 24.dp, end = 12.dp)) {
        TextButton(onClick = { expanded = !expanded; if (expanded && page == null) fetch() },
            modifier = Modifier.testTag("chat.expertHistory.$parentId").fillMaxWidth(), contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp)) {
            Text(stringResource(R.string.expert_child_history), Modifier.weight(1f), color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(if (expanded) "−" else "+")
        }
        if (expanded) {
            children.forEach { child ->
                val currentPage = page
                val currentRoomId = currentPage?.roomId
                TextButton(onClick = {
                    if (currentPage != null && currentRoomId != null) {
                        onOpen(ExpertHistoryTarget(parentId, currentRoomId, currentPage.sourceIdentity, child))
                    }
                },
                    enabled = currentRoomId != null, modifier = Modifier.fillMaxWidth().testTag("chat.expertChild.${child.conversationId}"),
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp)) {
                    Column(Modifier.fillMaxWidth()) {
                        Text(child.title.ifBlank { stringResource(R.string.expert_child_history) })
                        Text(stringResource(if (child.isCurrent) R.string.expert_child_current else R.string.expert_child_archived) + " · ${child.messageCount}",
                            style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
            if (failed) Text(stringResource(R.string.expert_child_load_failed), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            if (loading) LinearProgressIndicator(Modifier.fillMaxWidth())
            else if (failed || page == null || page?.hasMore == true) TextButton(onClick = { fetch(reset = failed) }) { Text(stringResource(if (failed) R.string.expert_child_retry else R.string.expert_child_more)) }
            else if (children.isEmpty()) Text(stringResource(R.string.expert_child_empty), Modifier.padding(12.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
internal fun ExpertChildHistoryDialog(
    target: ExpertHistoryTarget,
    load: suspend (Long?) -> com.nola.domain.projection.ConversationProjectionWindowV1,
    onContinue: suspend () -> Unit,
    onClose: () -> Unit,
) {
    val child = target.child
    key(target) {
        ReadOnlyConversationHistory(
            owner = child.conversationId,
            title = child.title,
            subtitle = stringResource(R.string.expert_child_read_only),
            emptyText = stringResource(R.string.expert_child_empty),
            failureText = stringResource(R.string.expert_child_load_failed),
            transcriptTag = "chat.expertHistory.transcript",
            assistantName = child.title.ifBlank { stringResource(R.string.chat_experts) },
            load = load,
            onContinue = onContinue.takeIf { child.active && child.isCurrent && child.agentRevision != null },
            onClose = onClose,
        )
    }
}

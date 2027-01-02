// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.nola.R
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.projection.CanonicalConversationProjector
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.projection.ConversationProjectionWindowV1
import com.nola.ui.components.NolaTopAppBar
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private const val FOLLOW_MS = 300L
private const val TASK_FOLLOW_MS = 1_000L

/** Read an existing Core journal without selecting a chat or creating a composer. A turn that still runs is followed. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ReadOnlyConversationHistory(
    owner: String,
    title: String?,
    subtitle: String,
    emptyText: String,
    failureText: String,
    transcriptTag: String,
    load: suspend (Long?) -> ConversationProjectionWindowV1,
    onClose: () -> Unit,
    assistantName: String? = null,
    onContinue: (suspend () -> Unit)? = null,
    onStop: (suspend (ConversationProjectionV1.ActiveRun) -> Unit)? = null,
    /** The work goes on, also where its conversation does not name a turn. */
    follows: Boolean = false,
) {
    var messages by remember(owner) { mutableStateOf(emptyList<ConversationMessage>()) }
    var window by remember(owner) { mutableStateOf<ConversationProjectionWindowV1?>(null) }
    var loading by remember(owner) { mutableStateOf(false) }
    var error by remember(owner) { mutableStateOf<String?>(null) }
    var continuing by remember(owner) { mutableStateOf(false) }
    var stopping by remember(owner) { mutableStateOf<String?>(null) }
    val stopFailed = stringResource(R.string.chat_stop_unconfirmed)
    val scope = rememberCoroutineScope()
    suspend fun read(reset: Boolean = false) {
        if (loading) return
        loading = true
        error = null
        val before = if (reset) null else window?.beforeOrdinal
        try {
            val incoming = load(before)
            check(incoming.projection.conversationId == owner)
            if (before != null) {
                check(incoming.projection.revision == window?.projection?.revision && incoming.eventSequence == window?.eventSequence)
            }
            if (incoming.hasMore) {
                val next = checkNotNull(incoming.beforeOrdinal)
                check(before == null || next < before)
            }
            val earlier = CanonicalConversationProjector.project(incoming.projection)
            messages = if (before == null) earlier else {
                val ids = earlier.mapTo(mutableSetOf()) { it.id }
                earlier + messages.filterNot { it.id in ids }
            }
            window = incoming
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            error = failureText
        } finally {
            loading = false
        }
    }

    /** The reply grew or ended. The pages read before stay. */
    suspend fun follow() {
        if (loading) return
        val incoming = load(null)
        val shown = window ?: return
        val latest = CanonicalConversationProjector.project(incoming.projection)
        val ids = latest.mapTo(mutableSetOf()) { it.id }
        messages = messages.filterNot { it.id in ids } + latest
        window = incoming.copy(beforeOrdinal = shown.beforeOrdinal, hasMore = shown.hasMore)
    }

    LaunchedEffect(owner) { read() }
    val running = window?.projection?.activeRun
    var followed by remember(owner) { mutableStateOf(false) }
    LaunchedEffect(owner, running?.runId, follows) {
        // The next read tries again. What is on the page stays.
        suspend fun next() = try { follow() } catch (cancelled: CancellationException) { throw cancelled } catch (_: Exception) { }
        if (running != null) while (true) { delay(FOLLOW_MS); next() }
        if (follows) { followed = true; while (true) { delay(TASK_FOLLOW_MS); next() } }
        // The last words can arrive together with the end.
        if (followed) next()
    }
    Dialog(onDismissRequest = { if (!continuing) onClose() }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxSize()) {
            Scaffold(
                modifier = Modifier.safeDrawingPadding(),
                contentWindowInsets = WindowInsets(0),
                topBar = {
                    Column {
                        NolaTopAppBar(
                            title = title ?: window?.projection?.title?.takeIf { it.isNotBlank() }
                                ?: stringResource(R.string.activity_run_title),
                            subtitle = subtitle,
                            onBack = { if (!continuing) onClose() },
                        ) {
                            if (running != null && onStop != null) IconButton(
                                enabled = stopping != running.runId, modifier = Modifier.testTag("history.stop"),
                                onClick = {
                                    stopping = running.runId
                                    scope.launch {
                                        try { onStop(running) } catch (cancelled: CancellationException) { throw cancelled }
                                        catch (_: Exception) { stopping = null; error = stopFailed }
                                    }
                                },
                            ) { Icon(NolaIcons.Stop, contentDescription = stringResource(R.string.chat_stop)) }
                            else IconButton(enabled = !continuing && !loading, onClick = { scope.launch { read(reset = true) } }) {
                                Icon(NolaIcons.Refresh, contentDescription = stringResource(R.string.common_refresh))
                            }
                        }
                        if (onContinue != null) {
                            TextButton(
                                enabled = !continuing && !loading && window != null && error == null,
                                onClick = {
                                    continuing = true
                                    scope.launch {
                                        try {
                                            onContinue()
                                            onClose()
                                        } catch (cancelled: CancellationException) {
                                            throw cancelled
                                        } catch (failure: Exception) {
                                            error = failure.localizedMessage ?: failureText
                                        } finally {
                                            continuing = false
                                        }
                                    }
                                },
                                modifier = Modifier.padding(horizontal = 12.dp),
                            ) { Text(stringResource(R.string.expert_child_continue)) }
                        }
                    }
                },
            ) { padding ->
                LazyColumn(
                    Modifier.fillMaxSize().padding(padding).testTag(transcriptTag),
                    contentPadding = PaddingValues(12.dp),
                ) {
                    item {
                        if (loading || continuing) LinearProgressIndicator(Modifier.fillMaxWidth())
                        error?.let {
                            Text(it, color = MaterialTheme.colorScheme.error)
                            TextButton(enabled = !loading, onClick = { scope.launch { read(reset = true) } }) {
                                Text(stringResource(R.string.common_retry))
                            }
                        }
                        if (window?.hasMore == true && error == null) {
                            TextButton(enabled = !loading, onClick = { scope.launch { read() } }) {
                                Text(stringResource(R.string.activity_load_more))
                            }
                        }
                        if (!loading && error == null && window != null && messages.isEmpty()) Text(emptyText)
                    }
                    items(messages, key = { it.id }) { message ->
                        MessageBubble(message = message, readOnlyHistory = true,
                            historyAuthor = assistantName?.takeIf { message.role == ChatRole.assistant })
                    }
                }
            }
        }
    }
}

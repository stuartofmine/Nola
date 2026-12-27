// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.screen.chat

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import com.nola.R
import com.nola.data.remote.api.WebHostStatusException
import com.nola.ui.components.NolaActionButton
import com.nola.ui.components.NolaListSearch
import com.nola.ui.components.NolaModalBottomSheet
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

@Composable
internal fun rememberConversationLock(
    actions: ChatContinuity, id: String?, visible: Boolean, remote: Boolean,
): ConversationLock? {
    val owner = LocalLifecycleOwner.current
    val context = LocalContext.current
    val held by actions.currentOwner.collectAsStateWithLifecycle()
    DisposableEffect(actions) {
        onDispose { if ((context as? Activity)?.isChangingConfigurations != true) actions.leave() }
    }
    // While the selected Host chat opens, keep the previous conversation out of view.
    if (visible && held != null && held != id) return null
    var result by remember(actions, id, visible, remote, held) {
        mutableStateOf<ConversationLock?>(if (visible && remote && id != null) null else ConversationLock())
    }
    if (visible && id != null) {
        DisposableEffect(id, actions) {
            onDispose { if ((context as? Activity)?.isChangingConfigurations != true) actions.leave(id) }
        }
        LaunchedEffect(actions, id, remote, owner, held) {
            owner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
                try {
                    actions.observe(id) { result = it }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    result = ConversationLock(requiresHandoff = remote, unavailable = true)
                } finally {
                    if (result?.held == true) result = null
                }
            }
        }
    }
    return result
}

@Composable
internal fun HandoffShield(status: ConversationLock?, back: () -> Unit, choose: () -> Unit) {
    BackHandler(onBack = back)
    Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background), contentAlignment = Alignment.Center) {
        if (status == null) {
            CircularProgressIndicator(Modifier.size(28.dp))
            return@Box
        }
        // The real transcript and its accessibility actions are deliberately absent.
        Column(Modifier.fillMaxWidth().padding(22.dp).blur(16.dp), verticalArrangement = Arrangement.spacedBy(34.dp)) {
            repeat(5) { index ->
                Box(Modifier.align(if (index % 2 == 0) Alignment.End else Alignment.Start)
                    .fillMaxWidth(if (index % 2 == 0) .54f else .84f).height(60.dp)
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = .4f), RoundedCornerShape(20.dp)))
            }
        }
        Surface(Modifier.padding(24.dp).testTag("chat.handoff.shield"), shape = RoundedCornerShape(22.dp),
            color = MaterialTheme.colorScheme.surfaceContainerHigh) {
            Column(Modifier.padding(22.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Icon(Icons.Filled.Lock, null, tint = MaterialTheme.colorScheme.onSurface)
                val occupied = status.status?.active == true
                Text(stringResource(if (occupied) R.string.handoff_busy else R.string.handoff_title),
                    style = MaterialTheme.typography.titleMedium)
                Text(stringResource(when {
                    status.unavailable -> R.string.handoff_lost
                    occupied -> R.string.handoff_locked
                    else -> R.string.handoff_hint
                }), style = MaterialTheme.typography.bodyLarge)
                if (!occupied) NolaActionButton(choose, Modifier.fillMaxWidth()) { Text(stringResource(R.string.handoff_choose)) }
                TextButton(back, Modifier.fillMaxWidth()) { Text(stringResource(R.string.conversations_title)) }
            }
        }
    }
}

@Composable
internal fun HandoffBanner(onReturn: () -> Unit) {
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)
        .padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Filled.Computer, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface)
        Spacer(Modifier.width(8.dp))
        Text(stringResource(R.string.handoff_here), Modifier.weight(1f),
            style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface)
        TextButton(onReturn, Modifier.testTag("chat.handoff.return").heightIn(min = 48.dp)) {
            Text(stringResource(R.string.handoff_return))
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ComputerConversationPicker(actions: ChatContinuity, dismiss: () -> Unit, open: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var query by remember { mutableStateOf("") }
    var directory by remember { mutableStateOf<ComputerDirectory?>(null) }
    var generation by remember { mutableIntStateOf(0) }
    var submitting by remember { mutableStateOf<String?>(null) }
    var failure by remember { mutableIntStateOf(0) }
    val focus = LocalFocusManager.current
    LaunchedEffect(generation) {
        directory = null
        failure = 0
        try {
            directory = actions.directory()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            failure = R.string.handoff_unavailable
        }
    }
    NolaModalBottomSheet(onDismissRequest = dismiss, modifier = Modifier.testTag("chat.handoff.picker")) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(horizontal = 20.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.handoff_choose), style = MaterialTheme.typography.titleLarge)
            Text(stringResource(R.string.handoff_hint), style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurface)
            if (failure != 0) {
                Text(stringResource(failure), color = MaterialTheme.colorScheme.error)
                TextButton({ generation++ }) { Text(stringResource(R.string.common_retry)) }
            }
            val page = directory
            if (page == null && failure == 0) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (page != null && failure == 0) {
                if (page.conversations.isNotEmpty()) {
                    NolaListSearch(query, stringResource(R.string.conversations_search_title), { query = it },
                        { focus.clearFocus() }, { query = "" }, Modifier.testTag("chat.handoff.search"))
                }
                val rows = remember(query, page) {
                    page.conversations.filter { it.title.contains(query.trim(), true) || it.id.contains(query.trim(), true) }
                }
                val format = remember { DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT) }
                if (rows.isEmpty()) Text(stringResource(R.string.handoff_empty), style = MaterialTheme.typography.bodyMedium)
                LazyColumn(Modifier.fillMaxWidth().weight(1f, fill = false)) {
                    items(rows, key = { it.id }) { item ->
                        Row(Modifier.fillMaxWidth().heightIn(min = 64.dp)
                            .clickable(enabled = !item.locked && submitting == null, role = Role.Button) {
                                if (submitting != null) return@clickable
                                submitting = item.id
                                scope.launch {
                                    try {
                                        open(actions.acquire(page.hostId, item))
                                    } catch (cancelled: CancellationException) {
                                        throw cancelled
                                    } catch (problem: Exception) {
                                        failure = when ((problem as? WebHostStatusException)?.statusCode) {
                                            404 -> R.string.handoff_unsupported
                                            409 -> R.string.handoff_locked
                                            else -> R.string.handoff_unavailable
                                        }
                                    } finally {
                                        submitting = null
                                    }
                                }
                            }.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f).padding(end = 8.dp)) {
                                Text(item.title.ifBlank { stringResource(R.string.conversation_untitled) },
                                    style = MaterialTheme.typography.bodyLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                if (item.updatedAt > 0) Text(format.format(Date(item.updatedAt)),
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            when {
                                submitting == item.id -> CircularProgressIndicator(Modifier.size(20.dp))
                                item.locked -> Icon(Icons.Filled.Lock, stringResource(R.string.handoff_busy))
                                else -> Text(stringResource(R.string.handoff_take), color = MaterialTheme.colorScheme.primary,
                                    style = MaterialTheme.typography.labelLarge)
                            }
                        }
                        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                    }
                }
            }
            TextButton(dismiss, Modifier.fillMaxWidth()) { Text(stringResource(R.string.common_cancel)) }
        }
    }
}

@Composable
internal fun rememberConversationTools(actions: ChatContinuity, owner: String?, locale: String, visible: Boolean): ConversationTools {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var expanded by remember(owner) { mutableStateOf(false) }
    val result by actions.side.collectAsStateWithLifecycle()
    var saving by remember { mutableStateOf(false) }
    var exportOwner by rememberSaveable { mutableStateOf<String?>(null) }
    fun notify(res: Int) = Toast.makeText(context, res, Toast.LENGTH_SHORT).show()
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri ->
        val id = exportOwner
        exportOwner = null
        if (uri != null && id != null && id == owner) {
            saving = true
            scope.launch {
                try {
                    actions.export(context, id, uri, locale)
                    notify(R.string.chat_transcript_saved)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    notify(R.string.chat_transcript_failed)
                } finally { saving = false }
            }
        }
    }
    if (expanded && owner != null && visible) {
        SideQuestionSheet(result?.takeIf { it.owner == owner }, { actions.ask(owner, it, locale) }) { expanded = false }
    }
    return ConversationTools(
        exporting = saving || exportOwner != null,
        ask = { prompt ->
            if (owner != null) {
                if (prompt.isNotBlank()) actions.ask(owner, prompt, locale)
                expanded = true
            }
        },
        export = {
            if (owner != null && !saving && exportOwner == null) {
                exportOwner = owner
                try { launcher.launch("Nola-" + System.currentTimeMillis() + ".txt") }
                catch (_: Exception) {
                    exportOwner = null
                    notify(R.string.chat_transcript_failed)
                }
            }
        },
        copy = {
            if (owner != null) scope.launch {
                try {
                    val id = actions.sourceId(owner)
                    val clip = ClipData.newPlainText(context.getString(R.string.chat_copy_session_id), id)
                    (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(clip)
                    notify(R.string.chat_session_id_copied)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    notify(R.string.chat_session_id_failed)
                }
            }
        },
    )
}

internal class ConversationTools(
    val exporting: Boolean, val ask: (String) -> Unit, val export: () -> Unit, val copy: () -> Unit,
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SideQuestionSheet(result: SideQuestion?, submit: (String) -> Unit, close: () -> Unit) {
    var editor by remember(result?.question, result?.failed) {
        mutableStateOf(TextFieldValue(result?.takeIf { it.failed }?.question.orEmpty()))
    }
    val focus = LocalFocusManager.current
    NolaModalBottomSheet(onDismissRequest = close, modifier = Modifier.testTag("chat.btw.sheet")) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().imePadding().verticalScroll(rememberScrollState())
            .padding(start = 20.dp, end = 20.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(stringResource(R.string.chat_btw_title), style = MaterialTheme.typography.titleLarge)
            Text(stringResource(R.string.chat_btw_hint), style = MaterialTheme.typography.bodyMedium)
            if (result != null) {
                if (!result.failed) Text(result.question, style = MaterialTheme.typography.titleMedium)
                if (result.pending) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (result.failed) Text(stringResource(R.string.chat_btw_failed), color = MaterialTheme.colorScheme.error)
                result.answer?.let { answer ->
                    SelectionContainer {
                        Text(answer, Modifier.testTag("chat.btw.answer"), style = MaterialTheme.typography.bodyLarge)
                    }
                }
            }
            if (result?.pending != true) {
                OutlinedTextField(editor, { editor = it }, Modifier.fillMaxWidth().testTag("chat.btw.input"),
                    label = { Text(stringResource(R.string.chat_btw_input)) }, minLines = 2, maxLines = 5,
                    shape = RoundedCornerShape(14.dp))
                NolaActionButton({
                    focus.clearFocus()
                    submit(editor.text)
                }, Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("chat.btw.ask"),
                    enabled = editor.text.isNotBlank() && editor.composition == null) {
                    Text(stringResource(R.string.chat_btw_ask))
                }
            }
            TextButton(close, Modifier.fillMaxWidth()) { Text(stringResource(R.string.common_close)) }
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaTextField
import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import com.nola.R
import com.nola.ui.components.MarkdownRenderer
import com.nola.ui.components.NolaActionButton
import com.nola.ui.components.NolaModalBottomSheet
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@Composable
internal fun rememberConversationLock(
    actions: ChatContinuity, id: String?, visible: Boolean, remote: Boolean, startedHere: (String) -> Boolean,
): ConversationLock? {
    val owner = LocalLifecycleOwner.current
    val context = LocalContext.current
    val held by actions.currentOwner.collectAsStateWithLifecycle()
    DisposableEffect(actions) {
        onDispose { if ((context as? Activity)?.isChangingConfigurations != true) actions.leave() }
    }
    // While the selected Host chat opens, keep the previous conversation out of view.
    if (visible && held != null && held != id) return null
    // A new chat gets its id with the first message. Nobody else can hold it yet,
    // and covering the page would tear down the transcript, the editor and the keyboard.
    val draft = remember(actions) { booleanArrayOf(false) }
    val continuesDraft = remember(actions, id) { draft[0] && id != null && startedHere(id) }
    SideEffect { draft[0] = visible && id == null }
    var result by remember(actions, id, visible, remote, held) {
        mutableStateOf<ConversationLock?>(if (visible && remote && id != null && !continuesDraft) null else ConversationLock())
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
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = .4f), RoundedCornerShape(NolaRadius.card)))
            }
        }
        Surface(Modifier.padding(24.dp).testTag("chat.handoff.shield"), shape = RoundedCornerShape(NolaRadius.message),
            color = MaterialTheme.colorScheme.surfaceContainerHigh) {
            Column(Modifier.padding(22.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Icon(NolaIcons.Lock, null, tint = MaterialTheme.colorScheme.onSurface)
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
internal fun HandoffBanner(computerName: String?, onReturn: () -> Unit) {
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)
        .padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(NolaIcons.Host, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface)
        Spacer(Modifier.width(8.dp))
        Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
            if (!computerName.isNullOrBlank()) {
                Text(computerName, Modifier.testTag("chat.handoff.source"), maxLines = 1,
                    overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.onSurface)
            }
            Text(stringResource(R.string.handoff_here), style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        TextButton(onReturn, Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).testTag("chat.handoff.return")) {
            Text(stringResource(R.string.handoff_return))
        }
    }
}

@Composable
internal fun rememberConversationTools(
    actions: ChatContinuity,
    owner: String?,
    locale: String,
    visible: Boolean,
    onOpenConversation: (String) -> Unit = {},
): ConversationTools {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var expanded by remember(owner) { mutableStateOf(false) }
    val result by actions.side.collectAsStateWithLifecycle()
    val visibleOwner by rememberUpdatedState(owner.takeIf { visible })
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
        SideQuestionSheet(
            result = result?.takeIf { it.owner == owner },
            submit = { actions.ask(owner, it, locale) },
            promote = { q, a ->
                actions.promote(owner, q, a, locale) { promotedId ->
                    if (expanded && visibleOwner == owner) {
                        expanded = false
                        onOpenConversation(promotedId)
                    }
                }
            },
            close = { expanded = false },
        )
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
private fun SideQuestionSheet(
    result: SideQuestion?,
    submit: (String) -> Unit,
    promote: (String, String) -> Unit,
    close: () -> Unit,
) {
    val context = LocalContext.current
    var editor by remember(result?.question, result?.failed) {
        mutableStateOf(TextFieldValue(result?.takeIf { it.failed }?.question.orEmpty()))
    }
    var copied by remember(result?.answer) { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1800)
            copied = false
        }
    }
    val focus = LocalFocusManager.current
    val busy = result?.pending == true || result?.promoting == true
    NolaModalBottomSheet(onDismissRequest = close, modifier = Modifier.testTag("chat.btw.sheet")) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().imePadding().verticalScroll(rememberScrollState())
            .padding(start = 20.dp, end = 20.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(stringResource(R.string.chat_btw_title), style = MaterialTheme.typography.titleLarge)
            Text(stringResource(R.string.chat_btw_hint), style = MaterialTheme.typography.bodyMedium)
            if (result?.answer == null && !busy) {
                Text(
                    stringResource(R.string.chat_btw_promote_hint),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (result != null) {
                if (!result.failed) Text(result.question, style = MaterialTheme.typography.titleMedium)
                if (result.pending) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (result.failed) Text(stringResource(R.string.chat_btw_failed), color = MaterialTheme.colorScheme.error)
                if (result.promoteFailed) Text(stringResource(R.string.chat_btw_promote_failed), color = MaterialTheme.colorScheme.error)
                result.answer?.let { answer ->
                    SelectionContainer {
                        Box(Modifier.fillMaxWidth().testTag("chat.btw.answer")) {
                            MarkdownRenderer(answer)
                        }
                    }
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        OutlinedButton(
                            onClick = {
                                val clip = ClipData.newPlainText(context.getString(R.string.chat_btw_title), answer)
                                (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(clip)
                                copied = true
                            },
                            enabled = !result.promoting,
                            modifier = Modifier.heightIn(min = 44.dp).testTag("chat.btw.copy"),
                        ) {
                            Icon(if (copied) NolaIcons.Check else NolaIcons.Copy, null, Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(if (copied) R.string.chat_btw_copied else R.string.chat_btw_copy_answer))
                        }
                        NolaActionButton(
                            onClick = { promote(result.question, answer) },
                            enabled = !result.promoting,
                            modifier = Modifier.weight(1f).heightIn(min = 44.dp).testTag("chat.btw.promote"),
                        ) {
                            if (result.promoting) {
                                CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                            } else {
                                Icon(NolaIcons.External, null, Modifier.size(16.dp))
                            }
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(if (result.promoting) R.string.chat_btw_promoting else R.string.chat_btw_promote))
                        }
                    }
                }
            }
            if (!busy) {
                NolaTextField(editor, { editor = it }, Modifier.fillMaxWidth().testTag("chat.btw.input"),
                    label = { Text(stringResource(R.string.chat_btw_input)) }, minLines = 2, maxLines = 5,)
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

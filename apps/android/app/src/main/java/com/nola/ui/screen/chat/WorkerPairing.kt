// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.ui.components.NolaMenu
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaTextField
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import com.nola.data.remote.dto.WorkerAccess
import com.nola.data.remote.dto.WorkerInvitation
import com.nola.data.remote.dto.WorkerTarget
import com.nola.ui.components.NolaChoiceFilterChip
import com.nola.ui.components.nolaChoiceChipBorder
import com.nola.ui.components.nolaChoiceChipColors
import com.nola.ui.components.rememberWorkerPairingStrings
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout

@Composable
internal fun WorkerPairingContent(
    target: ChatViewModel.HostConversationTarget,
    viewModel: ChatViewModel,
    operation: MutableState<Boolean>,
    onDone: () -> Unit,
) {
    val workerCopy = rememberWorkerPairingStrings()
    val focus = LocalFocusManager.current
    var busy by operation
    val scope = rememberCoroutineScope()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val scroll = rememberLazyListState()
    var records by remember { mutableStateOf<List<WorkerAccess>?>(null) }
    var draft by remember { mutableStateOf(WorkerTarget()) }
    var invite by remember { mutableStateOf<WorkerInvitation?>(null) }
    var connected by remember { mutableStateOf("") }
    var expired by remember { mutableStateOf(false) }
    var editing by remember { mutableStateOf(false) }
    var readFailed by remember { mutableStateOf(false) }
    var actionFailed by remember { mutableStateOf(false) }
    var checking by remember { mutableStateOf(false) }
    var retryPending by remember(target) { mutableStateOf(false) }
    var revision by remember { mutableIntStateOf(0) }
    var removing by remember { mutableStateOf<WorkerAccess?>(null) }
    val request = draft.resolved(records.orEmpty(), invite)
    val duplicate = records.orEmpty().any { it.bound && it.name == request.name }

    LaunchedEffect(target, lifecycle, revision, busy) {
        if (busy) return@LaunchedEffect
        val current = revision
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (isActive && revision == current) {
                val retry = retryPending
                retryPending = false
                checking = true
                try {
                    val next = withTimeout(12_000) { viewModel.workerAccess(target, retry = retry) }
                    ensureActive()
                    if (revision != current) return@repeatOnLifecycle
                    readFailed = false
                    records = next
                    val pending = invite
                    if (pending != null) {
                        val access = next.firstOrNull { it.id == pending.id }
                        if (access?.bound == true) {
                            connected = access.name
                            if (draft.resolved(next, pending) == pending.target) draft = draft.copy(name = "")
                            invite = null
                            editing = false
                        } else if (access == null || System.currentTimeMillis() >= pending.deadline) {
                            expired = true
                            invite = null
                            editing = false
                        }
                    }
                } catch (_: Exception) {
                    ensureActive()
                    if (revision == current) readFailed = true
                } finally {
                    if (revision == current) checking = false
                }
                delay(if (invite != null || readFailed) 3_000L else 20_000L)
            }
        }
    }

    fun change(remove: WorkerAccess? = null) {
        if (busy || readFailed || records == null || (remove == null && duplicate)) return
        if (remove != null && remove !in records.orEmpty()) {
            actionFailed = true
            return
        }
        focus.clearFocus()
        revision++
        checking = false
        busy = true
        actionFailed = false
        scope.launch {
            try {
                if (remove != null) {
                    withTimeout(15_000) { viewModel.revokeWorker(target, remove) }
                    ensureActive()
                    records = records?.filterNot { it.id == remove.id }
                    if (invite?.id == remove.id) invite = null
                    if (connected == remove.name) connected = ""
                } else {
                    val result = withTimeout(20_000) { viewModel.issueWorkerCode(target, request) }
                    ensureActive()
                    // A successful issue already returns the access record. Expose
                    // revoke alongside the code before the next list request.
                    val previous = invite?.id
                    records = listOf(result.access) + records.orEmpty().filterNot { it.id == previous || it.id == result.id }
                    invite = result
                    expired = false
                    connected = ""
                    editing = false
                }
                // The invitation swaps out most list items. Apply the new anchor on
                // the next measure without blocking the operation on a layout pass.
                scroll.requestScrollToItem(0)
            } catch (_: Exception) {
                ensureActive()
                actionFailed = true
            } finally {
                busy = false
                revision++
            }
        }
    }

    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(workerCopy("deviceSetup"), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        if (busy) {
            CircularProgressIndicator(Modifier.padding(12.dp).size(24.dp), strokeWidth = 2.dp)
        } else {
            IconButton(onClick = { retryPending = true; revision++ }, enabled = !checking) {
                Icon(NolaIcons.Refresh, contentDescription = workerCopy("refresh"))
            }
        }
        TextButton(onClick = onDone, enabled = !busy, modifier = Modifier.testTag("worker.pair.done")) {
            Text(workerCopy("done"))
        }
    }
    LazyColumn(
        state = scroll,
        modifier = Modifier.fillMaxWidth().navigationBarsPadding().imePadding().testTag("worker.pair.content"),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (readFailed || actionFailed) item("issue") {
            Text(workerCopy(if (readFailed) "pairingsUnavailable" else "pairFailed"), color = MaterialTheme.colorScheme.error)
        }
        val pending = invite
        if (pending == null || editing) {
            item("setup") {
                WorkerOptions(
                    draft = draft, defaultName = request.name, enabled = !busy,
                    duplicate = duplicate, update = { draft = it },
                )
            }
            item("generate") {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Button(
                        onClick = { change() },
                        enabled = !busy && !readFailed && !duplicate && records != null,
                        modifier = Modifier.weight(1f).testTag("worker.pair.issue"),
                    ) { Text(workerCopy(if (pending == null) "mintToken" else "newPairCode")) }
                    if (pending != null) {
                        TextButton(onClick = { draft = pending.target; editing = false }, enabled = !busy) {
                            Text(workerCopy("workerCancel"))
                        }
                    }
                }
            }
        } else item("device") {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(request.name, style = MaterialTheme.typography.titleSmall)
                    PairingHint(listOf(verifyOsName(request.os), workerCopy(request.modelSource + "Model"),
                        workerCopy(request.capability + "Cap")).joinToString(" · "))
                }
                TextButton(onClick = { editing = true }, enabled = !busy) { Text(workerCopy("editOptions")) }
            }
        }
        item("next") {
            if (connected.isNotEmpty()) {
                Text(workerCopy("pairComplete", "name" to connected), color = MaterialTheme.colorScheme.primary)
            } else {
                WorkerInstructions(request, pending, expired)
            }
        }
        val current = records.orEmpty()
        if (current.isNotEmpty()) item("access") {
            Text(workerCopy("pairAccess"), style = MaterialTheme.typography.titleSmall)
        }
        items(current, key = { "access-" + it.id }) { record ->
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(record.name, style = MaterialTheme.typography.titleSmall)
                    PairingHint(
                        listOf(
                            verifyOsName(record.os), workerCopy(record.source + "Model"),
                            workerCopy(if (record.bound) "bound" else "awaitingPair"),
                        ).joinToString(" · "),
                    )
                }
                TextButton(
                    onClick = { removing = record },
                    enabled = !busy && !readFailed,
                    modifier = Modifier.testTag(if (record.id == pending?.id) "worker.pair.revoke" else "worker.pair.revoke." + record.id),
                ) {
                    Text(workerCopy("revokePair"), color = if (busy || readFailed) LocalContentColor.current else MaterialTheme.colorScheme.error)
                }
            }
        }
    }
    removing?.let { record ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text(workerCopy("revokePair")) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(record.name, fontWeight = FontWeight.SemiBold)
                    Text(workerCopy(if (record.bound) "revokeNotice" else "revokePending"))
                    if (record.bound && record.source == "delegated") Text(workerCopy("rotateNotice"))
                }
            },
            confirmButton = {
                TextButton(
                    onClick = { removing = null; change(record) }, enabled = !busy && !readFailed,
                    modifier = Modifier.testTag("worker.pair.confirmRevoke"),
                ) { Text(workerCopy("confirmRevoke"), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { removing = null }) { Text(workerCopy("keepPair")) } },
        )
    }
}

@Composable
private fun PairingHint(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun StepTitle(number: String, title: String) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Surface(shape = CircleShape, color = MaterialTheme.colorScheme.primaryContainer) {
            Box(Modifier.sizeIn(minWidth = 26.dp, minHeight = 26.dp), contentAlignment = Alignment.Center) {
                Text(number, style = MaterialTheme.typography.labelLarge)
            }
        }
        Text(title, style = MaterialTheme.typography.titleSmall)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun WorkerChoiceGroup(
    values: List<String>,
    selection: String,
    enabled: Boolean,
    label: (String) -> String,
    tagPrefix: String = "worker.pair.option",
    onSelect: (String) -> Unit,
) {
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        values.forEach { item ->
            NolaChoiceFilterChip(
                selected = item == selection,
                enabled = enabled,
                onClick = { onSelect(item) },
                label = { Text(label(item)) },
                modifier = Modifier.testTag("$tagPrefix.$item"),
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WorkerOptions(
    draft: WorkerTarget, defaultName: String, enabled: Boolean, duplicate: Boolean, update: (WorkerTarget) -> Unit,
) {
    val workerCopy = rememberWorkerPairingStrings()
    var expanded by remember { mutableStateOf(false) }
    var choosing by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        StepTitle("1", workerCopy("pairHost"))
        WorkerChoiceGroup(listOf("windows", "macos", "linux"), draft.os, enabled, ::verifyOsName) {
            update(draft.copy(os = it))
        }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(workerCopy("modelSource"), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
            Box {
                OutlinedButton(onClick = { choosing = true }, enabled = enabled) {
                    Text(workerCopy(draft.modelSource + "Model"))
                    Spacer(Modifier.width(6.dp))
                    ExposedDropdownMenuDefaults.TrailingIcon(expanded = choosing)
                }
                NolaMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
                    listOf("host", "worker", "delegated").forEach { source ->
                        DropdownMenuItem(
                            text = { Text(workerCopy(source + "Model")) },
                            onClick = { update(draft.copy(modelSource = source)); choosing = false },
                        )
                    }
                }
            }
        }
        Text(
            workerCopy(if (draft.modelSource == "worker" && draft.os == "windows") "workerNoteWindows" else draft.modelSource + "Note"),
            style = MaterialTheme.typography.bodySmall,
            color = if (draft.modelSource == "delegated") MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        TextButton(onClick = { expanded = !expanded }, enabled = enabled, contentPadding = PaddingValues(horizontal = 0.dp)) {
            Text(workerCopy("deviceOptions"))
            ExposedDropdownMenuDefaults.TrailingIcon(expanded = expanded)
        }
        if (expanded || duplicate) {
            NolaTextField(
                value = draft.name, onValueChange = { update(draft.copy(name = it.take(128))) },
                label = { Text(workerCopy("nodeIdLabel")) },
                placeholder = { Text(defaultName) },
                singleLine = true, enabled = enabled, isError = duplicate,
                modifier = Modifier.fillMaxWidth(),
            )
            if (duplicate) Text(workerCopy("nameInUse"), color = MaterialTheme.colorScheme.error)
            Text(workerCopy("capLabel"), style = MaterialTheme.typography.bodyMedium)
            WorkerChoiceGroup(
                listOf("default", "gui", "headless"), draft.capability, enabled, { workerCopy(it + "Cap") },
            ) { update(draft.copy(capability = it)) }
        }
    }
}

@Composable
private fun WorkerInstructions(device: WorkerTarget, pending: WorkerInvitation?, expired: Boolean) {
    val workerCopy = rememberWorkerPairingStrings()
    val guide = when (device.os) {
        "windows" -> "pairGuideWindows"
        "macos" -> "pairGuideMac"
        else -> "pairGuideLinux"
    }
    Surface(
        modifier = Modifier.fillMaxWidth(), shape = RoundedCornerShape(NolaRadius.panel),
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            StepTitle("2", workerCopy("finishThere", "os" to verifyOsName(device.os)))
            Text(workerCopy(guide), style = MaterialTheme.typography.bodyMedium)
            if (pending?.target == device) {
                WorkerCode(pending)
            } else {
                PairingHint(workerCopy(when {
                    pending != null -> "pairOptionsChanged"
                    expired -> "pairCodeEnded"
                    else -> "pairWaiting"
                }))
                PairingHint(workerCopy("tokenScopeNote"))
            }
        }
    }
}

@Composable
private fun WorkerCode(pending: WorkerInvitation) {
    val workerCopy = rememberWorkerPairingStrings()
    val clipboard = LocalClipboardManager.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    fun remaining() = ((pending.deadline - System.currentTimeMillis() + 999) / 1_000L).coerceIn(0L, 300L)
    val seconds by produceState(remaining(), pending, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (isActive) {
                value = remaining()
                if (value == 0L) break
                delay(1_000L)
            }
        }
    }
    if (seconds == 0L) {
        PairingHint(workerCopy("pairCodeEnded"))
        return
    }
    HorizontalDivider()
    PairingHint(workerCopy("workerHost"))
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        SelectionContainer(Modifier.weight(1f)) {
            Text(pending.address, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.titleMedium)
        }
        IconButton(onClick = { clipboard.setText(AnnotatedString(pending.address)) }) {
            Icon(NolaIcons.Copy, contentDescription = workerCopy("workerHost"), modifier = Modifier.size(18.dp))
        }
    }
    val addrLower = pending.address.lowercase()
    if (addrLower.contains("127.0.0.1") || addrLower.contains("localhost") || addrLower.contains("[::1]")) {
        Text(com.nola.ui.components.rememberConnectionStrings("share.worker")("localOnly"), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(workerCopy("codeLabel"), Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
        Icon(NolaIcons.Clock, null, Modifier.size(16.dp))
        Spacer(Modifier.width(5.dp))
        Text(
            (seconds / 60).toString() + ":" + (seconds % 60).toString().padStart(2, '0'),
            fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.labelLarge,
            color = if (seconds <= 30L) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            pending.code.chunked(4).joinToString(" "), modifier = Modifier.weight(1f).testTag("worker.pair.code"),
            style = MaterialTheme.typography.headlineMedium, fontFamily = FontFamily.Monospace, fontWeight = FontWeight.SemiBold,
        )
        IconButton(onClick = { clipboard.setText(AnnotatedString(pending.code)) }) {
            Icon(NolaIcons.Copy, contentDescription = workerCopy("codeLabel"), modifier = Modifier.size(18.dp))
        }
    }
    PairingHint(workerCopy("tokenScopeNote"))
    if (pending.target.os == "linux") {
        val linuxCmd = "nola worker --pair " + pending.address + " --model-source " + pending.target.modelSource
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            SelectionContainer(Modifier.weight(1f)) {
                Text(linuxCmd, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
            }
            IconButton(onClick = { clipboard.setText(AnnotatedString(linuxCmd)) }) {
                Icon(NolaIcons.Copy, contentDescription = "Copy command", modifier = Modifier.size(18.dp))
            }
        }
    } else {
        Text(workerCopy("pairCompare"), style = MaterialTheme.typography.bodyMedium)
    }
    PairingHint(workerCopy("workerPin"))
    SelectionContainer {
        Text(pending.fingerprint, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
    }
}

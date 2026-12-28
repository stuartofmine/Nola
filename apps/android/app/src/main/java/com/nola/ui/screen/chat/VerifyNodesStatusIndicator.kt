// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import com.nola.ui.components.NolaBadge
import com.nola.ui.components.NolaColors
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material.icons.filled.Hub
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import com.nola.ui.components.rememberWorkerPairingStrings
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import com.nola.R
import com.nola.core.AgentCoreTaskHandle
import com.nola.core.TaskAssignment
import com.nola.data.remote.dto.VerifyDecision
import com.nola.data.remote.dto.VerifyNodes
import com.nola.data.remote.dto.VerifyRun
import com.nola.data.remote.dto.VerifyRunSummary
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout

internal fun verifyOsName(os: String) = when (os.lowercase()) {
    "macos" -> "macOS"
    "windows" -> "Windows"
    "linux" -> "Linux"
    else -> os
}

private fun verifyOsIcon(os: String): ImageVector = when (os.lowercase()) {
    "windows" -> Icons.Filled.GridView
    "linux" -> Icons.Filled.Terminal
    else -> Icons.Filled.Computer
}

@StringRes
private fun verificationStatus(state: String) = when (state) {
    "CODING" -> R.string.verify_coding
    "VERIFYING" -> R.string.verify_verifying
    "FIXING" -> R.string.verify_fixing
    "AWAITING_APPROVAL" -> R.string.verify_awaiting
    "APPROVED" -> R.string.verify_approved
    "CANCELLED", "cancelled" -> R.string.verify_cancelled
    "FAILED", "failed" -> R.string.verify_failed
    "running" -> R.string.verify_running
    "completed" -> R.string.canonical_completed
    "queued" -> R.string.chat_task_status_queued
    else -> R.string.verify_pending
}

private enum class VerifyPage { Runs, Task, Pairing }

private data class VerifyAction(val run: VerifyRun, val decision: VerifyDecision?)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun VerifyNodesStatusIndicator(
    target: ChatViewModel.HostConversationTarget, viewModel: ChatViewModel,
    chooseConversation: () -> Unit, conversationActive: Boolean,
    chooseComputer: (() -> Unit)? = null, chooseProject: () -> Unit,
) {
    val draft = remember(target) { WorkerTaskDraft() }
    var page by remember(target) { mutableStateOf(VerifyPage.Runs) }
    var confirming by remember { mutableStateOf<VerifyAction?>(null) }
    val copy = rememberWorkerPairingStrings()
    var status by remember { mutableStateOf<VerifyNodes?>(null) }
    var runs by remember { mutableStateOf<List<VerifyRunSummary>?>(null) }
    var expanded by remember { mutableStateOf(false) }
    var refreshDecision by remember { mutableStateOf(false) }
    var refresh by remember { mutableIntStateOf(0) }
    var nodeFailed by remember { mutableStateOf(false) }
    var runsFailed by remember { mutableStateOf(false) }
    var actionFailed by remember { mutableStateOf(false) }
    var loading by remember { mutableStateOf(false) }
    val operation = remember { mutableStateOf(false) }
    var actionBusy by operation
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val scope = rememberCoroutineScope()
    val hasConversation = !target.owner.isNullOrBlank()

    // Observe the page even during submission. The sheet and its polling effect
    // must switch back to the run list together when a receipt arrives.
    val currentPage = page
    val polling = currentPage == VerifyPage.Runs && !actionBusy && confirming == null
    LaunchedEffect(target, expanded, refresh, polling, lifecycle) {
        if (!polling) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            var failures = 0
            while (isActive) {
                loading = true
                try {
                    val next = withTimeout(12_000) { viewModel.verifyNodes(target) }
                    ensureActive()
                    status = next
                    nodeFailed = false
                    if (expanded && hasConversation) {
                        try {
                            val checks = withTimeout(12_000) { viewModel.verifyRuns(target) }
                            ensureActive()
                            runs = checks
                            runsFailed = false
                        } catch (_: Exception) {
                            ensureActive()
                            runsFailed = true
                        }
                    }
                } catch (_: Exception) {
                    ensureActive()
                    nodeFailed = true
                    runsFailed = expanded
                } finally {
                    loading = false
                }
                refreshDecision = false
                failures = if (nodeFailed || runsFailed) (failures + 1).coerceAtMost(4) else 0
                delay(when {
                    failures > 0 -> (2_000L shl failures).coerceAtMost(30_000L)
                    status?.host?.active == true -> 3_000L
                    expanded -> 6_000L
                    else -> 12_000L
                })
            }
        }
    }

    fun close() {
        if (actionBusy) return
        expanded = false
        page = VerifyPage.Runs
        confirming = null
        refreshDecision = false
        runs = null
        runsFailed = false
    }

    fun decide(run: VerifyRun, decision: VerifyDecision?) {
        if (actionBusy || refreshDecision || actionFailed || nodeFailed || runsFailed || runs?.any { it.run == run } != true) return
        actionBusy = true
        scope.launch {
            try {
                withTimeout(20_000) {
                    if (decision == null) viewModel.cancelVerifyRun(target, run)
                    else viewModel.verifyDecision(target, run, decision)
                }
            } catch (_: Exception) {
                ensureActive()
                actionFailed = true
            } finally {
                refreshDecision = true
                refresh++
                actionBusy = false
            }
        }
    }

    val host = status?.host
    // Collaboration icon reflects cross-device host/worker activity only,
    // never ordinary conversation generation.
    val active = !nodeFailed && host?.active == true
    val connected = !nodeFailed && host != null
    val title = stringResource(R.string.verify_title)
    val availability = when {
        nodeFailed -> stringResource(R.string.verify_unavailable)
        host?.totalNodes == 0 -> stringResource(R.string.verify_no_workers)
        host != null -> stringResource(R.string.verify_online_count, host.onlineNodes, host.totalNodes)
        else -> stringResource(R.string.verify_pending)
    }
    Surface(
        onClick = { expanded = true },
        modifier = Modifier.testTag("chat.verify.nodes.indicator").semantics {
            contentDescription = title
            stateDescription = when {
                active -> copy("activity") + " · " + availability
                connected -> copy("sharedHost") + " · " + availability
                else -> availability
            }
        },
        shape = CircleShape,
        color = if (active || connected) NolaColors.info.copy(alpha = 0.10f) else MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = when {
            nodeFailed -> MaterialTheme.colorScheme.error
            active || connected -> NolaColors.info
            else -> MaterialTheme.colorScheme.onSurfaceVariant
        },
    ) {
        Row(Modifier.defaultMinSize(minWidth = 38.dp).padding(horizontal = 10.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
                Icon(if (nodeFailed) Icons.Filled.Warning else Icons.Filled.Hub, null, Modifier.size(16.dp))
                if (active) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(24.dp).clearAndSetSemantics { },
                        color = LocalContentColor.current,
                        strokeWidth = 1.7.dp,
                    )
                }
            }
            if (!nodeFailed && host != null && host.totalNodes > 0) Text(host.onlineNodes.toString(), style = MaterialTheme.typography.labelMedium)
        }
    }
    if (!expanded) return
    ModalBottomSheet(
        onDismissRequest = ::close,
        sheetState = rememberModalBottomSheetState(
            skipPartiallyExpanded = true,
            confirmValueChange = { !actionBusy || it != SheetValue.Hidden },
        ),
    ) {
        if (currentPage == VerifyPage.Task) {
            WorkerTaskEditor(
                target, viewModel, draft, operation,
                onBack = { page = VerifyPage.Runs },
                onProject = { close(); chooseProject() },
                onFinish = { receipt ->
                    if (receipt != null) runs = listOf(receipt) + runs.orEmpty().filter { it.run.id != receipt.run.id }
                    actionFailed = receipt == null
                    refreshDecision = true
                    page = VerifyPage.Runs
                    refresh++
                },
            )
            return@ModalBottomSheet
        }
        if (currentPage == VerifyPage.Pairing) {
            WorkerPairingContent(
                target, viewModel, operation,
                onDone = { page = VerifyPage.Runs; refresh++ },
            )
            return@ModalBottomSheet
        }
        confirming?.let { action ->
            val run = action.run
            val titleKey = when (action.decision) {
                null -> "cancelQuestion"
                VerifyDecision.APPROVE -> "approveBtn"
                VerifyDecision.REQUEST_CHANGES -> "requestChangesBtn"
            }
            val notice = when (action.decision) {
                null -> "stopNotice"
                VerifyDecision.APPROVE -> "reviewNote"
                VerifyDecision.REQUEST_CHANGES -> "changesNotice"
            }
            AlertDialog(
                onDismissRequest = { confirming = null },
                title = { Text(copy(titleKey)) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (run.snapshotOid.isNotBlank()) {
                            Text(copy("snapshot", "oid" to run.snapshotOid.take(12)), fontFamily = FontFamily.Monospace)
                        }
                        (run.sandboxPath ?: run.repoRoot)?.let { SecondaryCopy(it) }
                        Text(copy(notice), Modifier.testTag("worker.task.notice"))
                    }
                },
                confirmButton = {
                    TextButton(
                        enabled = !actionBusy && runs?.any { it.run == run } == true,
                        onClick = { confirming = null; decide(run, action.decision) },
                        modifier = Modifier.testTag("worker.task.confirm"),
                    ) { Text(copy(if (action.decision == null) "cancelRun" else titleKey)) }
                },
                dismissButton = {
                    TextButton(onClick = { confirming = null }, modifier = Modifier.testTag("worker.task.dismiss")) {
                        Text(copy("workerCancel"))
                    }
                },
            )
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            IconButton(
                onClick = { refresh++; refreshDecision = actionFailed; actionFailed = false },
                enabled = !loading && !actionBusy,
                modifier = Modifier.testTag("chat.verify.refresh"),
            ) {
                Icon(Icons.Filled.Refresh, contentDescription = stringResource(R.string.verify_refresh))
            }
            TextButton(onClick = ::close, enabled = !actionBusy) { Text(stringResource(R.string.common_done)) }
        }
        LazyColumn(
            modifier = Modifier.fillMaxWidth().navigationBarsPadding().testTag("chat.verify.checks"),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (chooseComputer != null && !actionBusy) item("computer-chats") {
                ComputerChatsEntry({ close(); chooseComputer() }, Modifier.testTag("chat.verify.handoff"))
            }
            if (actionFailed) item("action-error") {
                Text(stringResource(R.string.verify_action_error), color = MaterialTheme.colorScheme.error)
            }
            if (nodeFailed) item("host-error") {
                Text(availability, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
            } else if (host != null) {
                item("host") { HostCard(host) }
                item("availability") { Text(availability, style = MaterialTheme.typography.titleSmall) }
                val nodes = status?.nodes.orEmpty()
                if (nodes.isEmpty()) item("no-nodes") {
                    Text(stringResource(R.string.verify_empty), style = MaterialTheme.typography.bodyMedium)
                }
                if (host.onlineNodes > 0 && hasConversation) item("new-task") {
                    Button(
                        onClick = { page = VerifyPage.Task },
                        modifier = Modifier.fillMaxWidth().testTag("worker.task.open"),
                        enabled = !runsFailed && !actionBusy && !actionFailed && !refreshDecision,
                    ) { Text(copy("newTask")) }
                }
                if (host.onlineNodes > 0 && !hasConversation) item("project-hint") {
                    Text(copy("requireGit"), style = MaterialTheme.typography.bodyMedium)
                    Button(
                        onClick = { close(); chooseConversation() },
                        modifier = Modifier.fillMaxWidth().padding(top = 8.dp).heightIn(min = 48.dp).testTag("worker.task.chooseConversation"),
                        enabled = !actionBusy,
                    ) { Text(stringResource(R.string.chat_choose_conversation)) }
                }
                item("pair-device") {
                    OutlinedButton(
                        onClick = { page = VerifyPage.Pairing },
                        modifier = Modifier.fillMaxWidth().testTag("worker.pair.open"),
                        enabled = !actionBusy,
                    ) {
                        Icon(Icons.Filled.Hub, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(copy("deviceSetup"))
                    }
                }
                items(nodes, key = { "worker-" + it.id }) { node -> WorkerCard(node) }
            } else item("host-status") {
                LoadingIndicatorRow()
            }
            if (hasConversation) {
                item("tasks") { Text(stringResource(R.string.verify_mine), style = MaterialTheme.typography.titleSmall) }
                val visible = runs
                if (runsFailed) item("error") {
                    Text(
                        stringResource(R.string.verify_runs_unavailable),
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error,
                    )
                }
                when {
                    visible == null -> if (!runsFailed) item("loading") { LoadingIndicatorRow() }
                    visible.isEmpty() -> if (!runsFailed) item("empty") { SecondaryCopy(stringResource(R.string.verify_no_runs)) }
                    else -> items(visible, key = { "check-" + it.run.id }) { entry ->
                        VerifyRunCard(entry, fresh = !runsFailed && !nodeFailed, canDecide = !actionBusy && !refreshDecision && !actionFailed) { run, decision ->
                            confirming = VerifyAction(run, decision)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LoadingIndicatorRow() {
    Box(Modifier.fillMaxWidth().padding(8.dp), contentAlignment = Alignment.Center) {
        CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
    }
}

@Composable
internal fun SecondaryCopy(text: String) {
    Text(text, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
}

@Composable
internal fun numberedVerifyCheck(number: Int?): String? {
    if (number == null || number !in 1..16) return null
    return rememberWorkerPairingStrings()("numberedCheck", "number" to number.toString())
}

@Composable
internal fun AgentCoreTaskHandle.taskHeading(): String? =
    assignment?.displayName ?: numberedVerifyCheck(verifyCheckNumber) ?: displayTitle

@Composable
internal fun TaskAssignmentInfo(task: AgentCoreTaskHandle) {
    TaskAssignmentInfo(task.assignment, task.claimedByNodeId, task.modelSource, task.verifyCheckNumber)
}

/** A requested device is not a receipt. Show the executor only after Core reports a claim. */
@Composable
private fun TaskAssignmentInfo(
    assignment: TaskAssignment?, claimedByNodeId: String?, modelSource: String?, checkNumber: Int?,
) {
    if (assignment == null && claimedByNodeId.isNullOrBlank() && modelSource.isNullOrBlank()) return
    val copy = rememberWorkerPairingStrings()
    val check = if (assignment?.displayName != null) numberedVerifyCheck(checkNumber) else null
    val target = assignment?.targetNodeId?.trim()?.takeIf(String::isNotEmpty)
    val claimed = claimedByNodeId?.trim()?.takeIf(String::isNotEmpty)
    val details = listOfNotNull(
        when (assignment?.kind) {
            "bot" -> copy("assignmentBot")
            "role" -> copy("assignmentRole")
            "node_bot" -> copy("assignmentNodeBot")
            else -> null
        },
        check,
        target?.takeUnless { it == claimed }?.let { copy("assignmentTarget") + " " + it },
        claimed?.let { copy("assignmentClaimed") + " " + it },
        when (modelSource) {
            "worker", "host", "delegated" -> copy(modelSource + "Model")
            else -> null
        },
    )
    if (details.isNotEmpty()) {
        Text(
            details.joinToString(" · "), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
internal fun WorkerCoordinatorNotice() {
    Row(
        modifier = Modifier.fillMaxWidth().testTag("worker.task.coordinator")
            .semantics { liveRegion = LiveRegionMode.Polite },
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(Icons.Filled.Schedule, null, Modifier.padding(top = 2.dp).size(18.dp), tint = MaterialTheme.colorScheme.primary)
        Text(
            stringResource(R.string.verify_waiting_for_coordinator_hint),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurface,
        )
    }
}

@Composable
private fun CheckCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        color = if (NolaColors.isDark) MaterialTheme.colorScheme.surfaceContainerHigh else MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, NolaColors.hairlineBorder),
        shape = RoundedCornerShape(16.dp),
    ) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(9.dp), content = content)
    }
}

@Composable
private fun HostCard(host: VerifyNodes.Host) {
    CheckCard(Modifier.testTag("chat.verify.host")) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Icon(verifyOsIcon(host.os), null, tint = MaterialTheme.colorScheme.primary)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(stringResource(R.string.verify_host) + " · " + verifyOsName(host.os), style = MaterialTheme.typography.titleSmall)
                SecondaryCopy(if (host.invoked) stringResource(R.string.verify_active, host.activeRuns) else stringResource(R.string.verify_host_idle))
            }
            if (host.invoked) Icon(Icons.Filled.Bolt, null, tint = MaterialTheme.colorScheme.primary)
        }
    }
}

@Composable
private fun WorkerCard(node: VerifyNodes.Node) {
    CheckCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Icon(verifyOsIcon(node.os), null, tint = if (node.online) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(node.id, style = MaterialTheme.typography.titleSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                val system = verifyOsName(node.os)
                SecondaryCopy(if (node.online) {
                    system + " · " + stringResource(R.string.verify_slots, node.busySlots, node.maxSlots)
                } else system)
            }
            NolaBadge(
                stringResource(when {
                    node.invoked -> R.string.verify_running
                    node.online -> R.string.verify_online
                    else -> R.string.verify_offline
                }),
                tint = when {
                    node.invoked -> NolaColors.info
                    node.online -> NolaColors.success
                    else -> NolaColors.inkMuted
                },
            )
        }
    }
}

@Composable
internal fun VerifyRunCard(
    entry: VerifyRunSummary, fresh: Boolean, canDecide: Boolean, decide: (VerifyRun, VerifyDecision?) -> Unit,
) {
    val run = entry.run
    val workerCopy = rememberWorkerPairingStrings()
    val jobs = entry.jobs.filter { it.epoch == run.epoch }
    val awaitingClaim = run.phase == "VERIFYING" && jobs.isNotEmpty() && jobs.all { it.status == "queued" }
    val singleQueuedAssignment = awaitingClaim && jobs.singleOrNull()?.assignment != null
    val label = when {
        run.phase == "CODING" && jobs.isEmpty() -> workerCopy("notDispatched")
        awaitingClaim -> workerCopy("awaitingClaim")
        run.phase == "CODING" && jobs.all {
            it.mode == "agent_loop" && it.access == "read_only" && it.status == "completed"
        } -> workerCopy(if (run.snapshotOid.isBlank()) "job.completed" else "reviewDone")
        else -> stringResource(verificationStatus(run.phase))
    }
    CheckCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box(Modifier.weight(1f)) {
                NolaBadge(label, tint = when (run.phase) {
                    "APPROVED" -> NolaColors.success
                    "FAILED" -> NolaColors.danger
                    "AWAITING_APPROVAL", "VERIFYING", "FIXING" -> NolaColors.info
                    else -> NolaColors.inkMuted
                })
            }
            SecondaryCopy(stringResource(R.string.verify_epoch, run.epoch))
        }
        if (run.snapshotOid.isNotBlank()) SelectionContainer {
            Text(
                stringResource(R.string.verify_snapshot, run.snapshotOid.take(12)),
                style = MaterialTheme.typography.bodySmall,
                fontFamily = FontFamily.Monospace,
            )
        }
        jobs.forEach { job ->
            key(job.id) {
                val checkTitle = job.assignment?.displayName ?: numberedVerifyCheck(job.verifyCheckNumber)
                Text(
                    listOfNotNull(
                        checkTitle,
                        job.targetOs.takeUnless { it.equals("any", ignoreCase = true) }?.let(::verifyOsName),
                        if (singleQueuedAssignment && checkTitle != null) null else stringResource(verificationStatus(job.status)),
                    ).joinToString(" · "),
                    style = MaterialTheme.typography.titleSmall,
                )
                TaskAssignmentInfo(job.assignment, job.claimedByNodeId, job.modelSource, job.verifyCheckNumber)
                if (fresh && run.phase == "VERIFYING" && job.status == "running" && job.waitingForCoordinator) {
                    WorkerCoordinatorNotice()
                }
                val instruction = job.command?.takeIf { it.isNotBlank() } ?: job.goal?.takeIf { it.isNotBlank() }
                    ?: job.subtaskId.takeIf { checkTitle == null }
                if (instruction != null) {
                    SelectionContainer {
                        Text(
                            instruction,
                            fontFamily = if (job.command.isNullOrBlank()) FontFamily.Default else FontFamily.Monospace,
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                }
                if (!job.summary.isNullOrBlank()) {
                    var showing by remember { mutableStateOf(false) }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        TextButton(
                            onClick = { showing = !showing },
                            modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("worker.task.results"),
                        ) {
                            Text(workerCopy("results"))
                            Spacer(Modifier.weight(1f))
                            Icon(if (showing) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore, contentDescription = null)
                        }
                        if (showing) MessageCopyAction(job.summary, compact = true)
                    }
                    if (showing) Surface(
                        color = NolaColors.chrome, modifier = Modifier.fillMaxWidth(), shape = RoundedCornerShape(12.dp),
                    ) {
                        SelectionContainer {
                            Text(
                                job.summary, Modifier.padding(12.dp), style = MaterialTheme.typography.bodyMedium,
                                fontFamily = if (job.command.isNullOrBlank()) FontFamily.Default else FontFamily.Monospace,
                            )
                        }
                    }
                }
            }
        }
        val branch = entry.verifiedBranch
        if (branch != null) {
            SelectionContainer { Text(branch, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall) }
        } else if (run.phase == "AWAITING_APPROVAL" && run.snapshotOid.isNotBlank()) {
            Text(stringResource(R.string.verify_review_note), style = MaterialTheme.typography.bodyMedium)
            Button(
                onClick = { decide(run, VerifyDecision.APPROVE) },
                enabled = fresh && canDecide,
                modifier = Modifier.fillMaxWidth().testTag("worker.task.approve"),
            ) { Text(stringResource(R.string.verify_approve_btn)) }
            OutlinedButton(
                onClick = { decide(run, VerifyDecision.REQUEST_CHANGES) },
                enabled = fresh && canDecide,
                modifier = Modifier.fillMaxWidth(),
            ) { Text(stringResource(R.string.verify_request_changes_btn)) }
        } else if (run.phase == "VERIFYING" || run.phase == "FIXING") {
            OutlinedButton(
                onClick = { decide(run, null) },
                enabled = fresh && canDecide,
                modifier = Modifier.fillMaxWidth().testTag("worker.task.cancelRun"),
            ) {
                Text(workerCopy("cancelRun"), color = MaterialTheme.colorScheme.error)
            }
        }
    }
}

package com.nola.ui.screen.chat

import android.content.Context
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import android.graphics.Bitmap
import android.graphics.pdf.PdfRenderer
import android.net.Uri
import android.os.ParcelFileDescriptor
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.*
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.*
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.core.AgentCoreTaskHandle
import com.nola.data.local.remoteGoalControlInput
import com.nola.data.repository.*
import com.nola.domain.model.*
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.ui.components.*
import com.nola.ui.screen.scheduled.ScheduleTimeFields
import com.nola.ui.screen.scheduled.ScheduleTimeValidation
import com.nola.ui.screen.scheduled.validateScheduleTime
import com.nola.ui.theme.NolaConcepts
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.*
import kotlinx.serialization.json.JsonObject
import java.io.File
import java.text.DateFormat
import java.util.*

internal enum class ConversationInspector(val label: Int) {
    Progress(R.string.inspector_progress), Resources(R.string.inspector_resources), Settings(R.string.inspector_settings)
}

internal fun toggleInspector(current: ConversationInspector?, target: ConversationInspector): ConversationInspector? =
    target.takeUnless { it == current }

private val GOAL_POLL_DELAYS_MS = listOf(500L, 1_000L, 2_000L, 4_000L, 6_000L, 8_000L, 10_000L, 12_000L, 15_000L)
private val TERMINAL_GOAL_STATUSES = setOf("completed", "failed", "cancelled")

@Composable
private fun GoalContinuationDialog(
    nextWakeAtEpochMs: Long?,
    local: Boolean,
    onDismiss: () -> Unit,
    onSchedule: (Long) -> Unit,
) {
    var zone by rememberSaveable { mutableStateOf(java.time.ZoneId.systemDefault().id) }
    var time by rememberSaveable {
        val start = nextWakeAtEpochMs?.takeIf { it > System.currentTimeMillis() }?.let(java.time.Instant::ofEpochMilli)
            ?: java.time.Instant.now().plusSeconds(3600)
        mutableStateOf(start.atZone(java.time.ZoneId.of(zone)).withSecond(0).withNano(0).toOffsetDateTime().toString())
    }
    var expired by remember(time, zone) { mutableStateOf(false) }
    val parsed = remember(time, zone) { validateScheduleTime("once", time, zone) }
    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.goal_feedback_schedule)) },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ScheduleTimeFields("once", time, zone) { value, updatedZone ->
                    time = value
                    zone = updatedZone
                }
                if (local) Text(stringResource(R.string.goal_feedback_foreground),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (expired) Text(stringResource(R.string.goal_feedback_future), color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = {
            TextButton(
                modifier = Modifier.testTag("goal.schedule.confirm"),
                enabled = parsed is ScheduleTimeValidation.Valid && !expired,
                onClick = {
                    val current = validateScheduleTime("once", time, zone) as? ScheduleTimeValidation.Valid
                    if (current == null) expired = true
                    else onSchedule(java.time.OffsetDateTime.parse(current.wireValue).toInstant().toEpochMilli())
                },
            ) { Text(stringResource(R.string.common_confirm)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ConversationProgressPanel(
    sessionTitle: String?,
    state: ChatUiState,
    load: suspend (String) -> ConversationProgress,
    pendingControl: suspend (String) -> Boolean,
    submitControl: suspend (String, JsonObject?) -> ConversationProgress,
    onClose: () -> Unit,
    discardControl: suspend (String) -> Unit = {},
    initialObjective: String = "",
    controlDispatch: suspend (String, String, String, String?) -> JsonObject = { _, _, _, _ -> JsonObject(emptyMap()) },
    expertChildren: @Composable (String) -> Unit = {},
) {
    val owner = state.conversationId
    val host = state.executionHostBinding
    var value by remember(owner, host) { mutableStateOf<ConversationProgress?>(null) }
    var failed by remember(owner, host) { mutableStateOf(false) }
    var loading by remember(owner, host) { mutableStateOf(owner != null) }
    val scope = rememberCoroutineScope()
    var objective by rememberSaveable(owner) { mutableStateOf(initialObjective) }
    var showComposer by rememberSaveable(owner) { mutableStateOf(initialObjective.isNotBlank()) }
    LaunchedEffect(owner, initialObjective) {
        if (initialObjective.isNotBlank()) {
            if (objective.isBlank()) objective = initialObjective
            showComposer = true
        }
    }
    val hostList by rememberUpdatedState(state.hostTaskList?.takeIf {
        it.conversationId == owner && (host != null || state.currentModel?.source == ModelInfo.ModelSource.WebHost)
    })
    var confirmedFrame by remember(owner, host) {
        mutableStateOf<com.nola.data.remote.sse.SseEvent.TaskProjection?>(null)
    }
    var constraintsText by rememberSaveable(owner) { mutableStateOf("") }
    var pending by remember(owner, host) { mutableStateOf(false) }
    var submitting by remember(owner, host) { mutableStateOf(false) }
    var cancelRequest by remember(owner, host) { mutableStateOf<GoalControlObservation?>(null) }
    var scheduleRequest by remember(owner, host) { mutableStateOf<GoalControlObservation?>(null) }
    val changedMessage = stringResource(R.string.goal_feedback_conflict)
    val ownerMessage = stringResource(R.string.goal_feedback_owner)
    val operationFailedMessage = stringResource(R.string.goal_operation_failed)
    var controlError by remember(owner, host) { mutableStateOf<String?>(null) }

    fun submit(action: String?, prepared: JsonObject? = null) {
        if (failed || submitting || (action == "start" && objective.isBlank())) return
        val capturedOwner = owner ?: return
        val observed = value?.goalControl?.takeUnless { action == "start" }
        val parsedConstraints = if (action == "start") constraintsText.split('\n', ',').map(String::trim).filter(String::isNotEmpty) else emptyList()
        val control = prepared ?: action?.let {
            remoteGoalControlInput(UUID.randomUUID().toString(), it, observed?.goalId, observed?.controlToken, if (it == "start") objective else "", parsedConstraints)
        }
        submitting = true; controlError = null
        scope.launch {
            try {
                val frame = hostList
                val updated = submitControl(capturedOwner, control)
                ensureActive()
                confirmedFrame = frame
                check(updated.conversationId == capturedOwner)
                value = updated
                failed = false
                if ((action == "start" || action == null) && updated.objective != null) {
                    objective = ""
                    constraintsText = ""
                    showComposer = false
                }
            }
            catch (c: CancellationException) { throw c }
            catch (e: Exception) {
                controlError = when (e.message) {
                    "goal_revision_conflict", "goal_already_active", "idempotency_conflict" -> changedMessage
                    "source_store_epoch_mismatch", "goal_ownership_mismatch", "host_identity_mismatch" -> ownerMessage
                    else -> e.localizedMessage?.takeIf { it.isNotBlank() } ?: operationFailedMessage
                }
            }
            finally {
                try { pending = pendingControl(capturedOwner) }
                catch (c: CancellationException) { throw c }
                catch (_: Exception) { pending = true; controlError = operationFailedMessage }
                finally { submitting = false }
            }
        }
    }

    var refresh by remember(owner, host) { mutableIntStateOf(0) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val busy by rememberUpdatedState(state.processingState != ProcessingState.Idle || state.activeResponseId != null)
    LaunchedEffect(owner, host, refresh, submitting, lifecycle) {
        if (owner == null) { value = null; loading = false; return@LaunchedEffect }
        if (submitting) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            loading = value == null
            var attempt = 0
            while (isActive) {
                try {
                    val frame = hostList
                    val snapshot = load(owner)
                    check(snapshot.conversationId == owner)
                    val outstanding = pendingControl(owner)
                    ensureActive()
                    if (pending && !outstanding) controlError = null
                    pending = outstanding
                    value = snapshot
                    confirmedFrame = frame
                    failed = false
                } catch (c: CancellationException) { throw c }
                catch (_: Exception) { failed = true; loading = false; return@repeatOnLifecycle }
                loading = false
                val active = busy || value?.tasks?.tasks?.values?.any { it.state.isActive } == true ||
                    value?.status == "running" || value?.status == "pending"
                val interval = when {
                    pending -> GOAL_POLL_DELAYS_MS[attempt.coerceAtMost(GOAL_POLL_DELAYS_MS.lastIndex)].also { attempt++ }
                    active -> 3_000L
                    else -> 15_000L
                }
                delay(interval)
            }
        }
    }
    scheduleRequest?.let { observed ->
        GoalContinuationDialog(
            nextWakeAtEpochMs = value?.nextWakeAtEpochMs,
            local = host == null && state.currentModel?.source != ModelInfo.ModelSource.WebHost,
            onDismiss = { scheduleRequest = null },
            onSchedule = { whenMs ->
                scheduleRequest = null
                if (value?.goalControl?.goalId != observed.goalId || value?.goalControl?.controlToken != observed.controlToken || failed || pending) {
                    controlError = changedMessage
                } else {
                    submit("schedule", remoteGoalControlInput(UUID.randomUUID().toString(), "schedule",
                        observed.goalId, observed.controlToken, wakeAtEpochMs = whenMs))
                }
            },
        )
    }
    cancelRequest?.let { observed ->
        NolaAlertDialog(
            onDismissRequest = { cancelRequest = null },
            title = { Text(stringResource(R.string.goal_cancel)) },
            text = { Text(stringResource(R.string.goal_cancel_explanation)) },
            confirmButton = {
                NolaActionButton(onClick = {
                    cancelRequest = null
                    if (value?.goalControl?.goalId != observed.goalId || value?.goalControl?.controlToken != observed.controlToken || failed || pending) {
                        controlError = changedMessage
                    } else {
                        submit("cancel", remoteGoalControlInput(UUID.randomUUID().toString(), "cancel", observed.goalId, observed.controlToken, ""))
                    }
                }, destructive = true, modifier = Modifier.heightIn(min = 44.dp)) {
                    Text(stringResource(R.string.goal_cancel))
                }
            },
            dismissButton = { TextButton(onClick = { cancelRequest = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }
    Column(Modifier.fillMaxSize()) {
        NolaTopAppBar(title = stringResource(R.string.inspector_progress), onBack = onClose) {
            IconButton(onClick = { refresh++ }, enabled = !loading && !submitting) { Icon(NolaIcons.Refresh, stringResource(R.string.common_refresh)) }
        }
        Column(Modifier.weight(1f).imePadding().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (loading || submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (failed) {
                Text(stringResource(R.string.inspector_progress_unavailable), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = { refresh++ }) { Text(stringResource(R.string.common_refresh)) }
            }
            // Host list cursors are subscription-local. Never compare them with durable
            // task revisions or overlay a frame that predates the completed Core read.
            val live = hostList?.takeIf { it !== confirmedFrame || value?.tasks == null }
            val durable = value?.tasks
            val runtime = state.coreTaskProjection.takeIf { owner != null && it.sessionId == owner }
            val displayedProjection = live?.projection ?: when {
                durable == null -> runtime
                runtime != null && runtime.revision > durable.revision -> runtime
                else -> durable
            }
            val displayedProgress = value?.let { p -> live?.planRows?.let { p.copy(todos = it) } ?: p }
            val activeTasks = remember(displayedProjection, owner) {
                displayedProjection?.orderedTasks.orEmpty().filter {
                    owner != null && it.ownerSessionId.isNotBlank() &&
                        (it.ownerSessionId == displayedProjection?.sessionId || it.ownerSessionId == owner)
                }
            }
            val (dispatched, ownTasks) = remember(activeTasks) { activeTasks.partition { it.view != null } }
            if (owner != null && dispatched.isNotEmpty()) DispatchedWork(
                dispatched, control = { action, id, prompt -> controlDispatch(owner, action, id, prompt) }, onChanged = { refresh++ },
            )
            if (owner != null && (ownTasks.isNotEmpty() || busy || !displayedProgress?.todos.isNullOrEmpty())) {
                FocusAndDelegationOverview(
                    mainSessionTitle = sessionTitle?.takeIf { it.isNotBlank() } ?: "Nola",
                    isMainRunning = state.processingState != ProcessingState.Idle || state.activeResponseId != null,
                    progress = displayedProgress, tasks = ownTasks,
                )
            }
            displayedProgress?.let { progress ->
                val canEdit = !failed && (host != null || state.currentModel?.source != ModelInfo.ModelSource.WebHost)
                val canStart = progress.goalControl?.canSubmit ?: (progress.status == null ||
                    (progress.status in TERMINAL_GOAL_STATUSES && progress.goalControl?.canResume != true))
                val local = host == null && state.currentModel?.source != ModelInfo.ModelSource.WebHost
                val hasGoal = progress.objective != null || progress.status != null ||
                    progress.latestContractRun != null || progress.nextWakeAtEpochMs != null
                controlError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                if (hasGoal || (canEdit && pending)) {
                    GoalProgressCard(progress, local) {
                        val observed = progress.goalControl
                        if (canEdit && pending) {
                            Text(stringResource(R.string.goal_operation_pending))
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                TextButton(onClick = { submit(null) }, enabled = !submitting) { Text(stringResource(R.string.goal_operation_retry)) }
                                TextButton(enabled = !submitting, onClick = {
                                    val capturedOwner = owner ?: return@TextButton
                                    submitting = true
                                    controlError = null
                                    scope.launch {
                                        try { discardControl(capturedOwner); pending = pendingControl(capturedOwner) }
                                        catch (c: CancellationException) { throw c }
                                        catch (e: Exception) { controlError = e.message?.takeIf { it.isNotBlank() } ?: operationFailedMessage }
                                        finally { submitting = false }
                                    }
                                }) { Text(stringResource(R.string.goal_discard_pending)) }
                            }
                        } else if (canEdit && !canStart && observed?.controlToken != null) {
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                if (observed.canPause) NolaActionButton(onClick = { submit("pause") }, enabled = !submitting) {
                                    Text(stringResource(R.string.goal_pause))
                                }
                                if (observed.canResume) NolaActionButton(onClick = { submit("resume") }, enabled = !submitting) {
                                    Text(stringResource(R.string.goal_resume))
                                }
                                if (observed.canCancel) {
                                    TextButton(
                                        modifier = Modifier.testTag("goal.schedule"),
                                        enabled = !submitting,
                                        onClick = { scheduleRequest = observed },
                                    ) {
                                        Icon(NolaIcons.Clock, contentDescription = null, modifier = Modifier.size(18.dp))
                                        Spacer(Modifier.width(4.dp))
                                        Text(stringResource(R.string.scheduled_schedule))
                                    }
                                    TextButton(enabled = !submitting, onClick = { cancelRequest = observed }) {
                                        Text(stringResource(R.string.goal_cancel), color = MaterialTheme.colorScheme.error)
                                    }
                                }
                            }
                        }
                    }
                }
                if (canEdit && !pending && canStart) {
                    NolaCard {
                        TextButton(
                            modifier = Modifier.fillMaxWidth().testTag("goal.new"),
                            onClick = { showComposer = !showComposer }, enabled = !submitting,
                        ) {
                            Icon(NolaIcons.Goal, contentDescription = null)
                            Spacer(Modifier.width(8.dp))
                            Text(stringResource(R.string.goal_feedback_new), modifier = Modifier.weight(1f))
                            Icon(if (showComposer) NolaIcons.ChevronUp else NolaIcons.ChevronDown, contentDescription = null)
                        }
                        if (showComposer) {
                            Text(stringResource(R.string.goal_guidance), color = MaterialTheme.colorScheme.onSurfaceVariant)
                            if (!local) Text(stringResource(R.string.goal_feedback_host_model),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            NolaTextField(objective, { objective = it }, label = { Text(stringResource(R.string.goal_objective)) },
                                placeholder = { Text(stringResource(R.string.goal_example)) }, minLines = 3, maxLines = 8,
                                enabled = !submitting, modifier = Modifier.fillMaxWidth().testTag("goal.objective"))
                            NolaTextField(constraintsText, { constraintsText = it }, label = { Text(stringResource(R.string.goal_constraints)) },
                                placeholder = { Text(stringResource(R.string.goal_constraints_hint)) }, minLines = 1, maxLines = 4,
                                enabled = !submitting, modifier = Modifier.fillMaxWidth())
                            NolaActionButton(onClick = { submit("start") }, enabled = !submitting && objective.isNotBlank(),
                                modifier = Modifier.heightIn(min = 46.dp).testTag("goal.start")) {
                                Text(stringResource(R.string.goal_start))
                            }
                        }
                    }
                }
                if (!hasGoal && !pending && !failed && !busy && !showComposer && activeTasks.isEmpty() &&
                    progress.requirements.isEmpty() && progress.todos.isEmpty()) {
                    Text(stringResource(R.string.inspector_no_plan), color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                ProgressItems(stringResource(R.string.inspector_requirements), progress.requirements)
                ProgressItems(stringResource(R.string.inspector_plan), progress.todos)
            }
            if (owner == null) Text(stringResource(R.string.inspector_conversation_needed)) else expertChildren(owner)
        }
    }
}

@Composable
private fun GoalProgressCard(
    progress: ConversationProgress,
    local: Boolean,
    controls: @Composable ColumnScope.() -> Unit,
) {
    NolaCard(modifier = Modifier.testTag("inspector.goal.card"), plain = false) {
        if (progress.objective != null || progress.status != null) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(NolaIcons.Goal, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                Text(stringResource(R.string.goal_objective), style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
                progress.status?.let { NolaBadge(progressStatusText(it), tint = progressStatusTint(it)) }
            }
            progress.objective?.let { SelectionContainer { Text(it, style = MaterialTheme.typography.titleMedium) } }
        }
        progress.nextWakeAtEpochMs?.takeIf { it > 0 }?.let { wakeMs ->
            val formattedWake = remember(wakeMs, LocalConfiguration.current) {
                DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(wakeMs))
            }
            Text(stringResource(R.string.goal_next_wake_format, formattedWake), style = MaterialTheme.typography.labelLarge)
            if (local) Text(stringResource(R.string.goal_feedback_foreground),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        val question = progress.work.lastOrNull { it.status == "needs_user" }
        if (question != null) SelectionContainer { Text(question.text, style = MaterialTheme.typography.bodyMedium) }
        controls()
        val additionalConstraints = remember(progress) {
            val shown = progress.requirements.mapTo(mutableSetOf()) { it.text.trim() }
            progress.constraints.map(String::trim).filter { it.isNotEmpty() && shown.add(it) }
        }
        if (additionalConstraints.isNotEmpty()) {
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            NolaSectionTitle(title = stringResource(R.string.goal_saved_constraints))
            additionalConstraints.forEach { SelectionContainer { Text(it, style = MaterialTheme.typography.bodyMedium) } }
        }
        progress.latestContractRun?.let { run ->
            Column(Modifier.testTag("goal.contract." + run.runId), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                NolaSectionTitle(title = stringResource(R.string.goal_latest_step))
                if (run.objective.isNotBlank() && run.objective != progress.objective) Text(run.objective, style = MaterialTheme.typography.bodyMedium)
                NolaBadge(progressStatusText(run.status), tint = progressStatusTint(run.status))
            }
        }
        val notes = remember(progress.work) { progress.work.filterNot { it.status == "needs_user" } }
        if (notes.isNotEmpty()) {
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            NolaSectionTitle(title = stringResource(R.string.inspector_progress))
            notes.forEach { note ->
                key(note.id) {
                    SelectionContainer { Text(note.text, style = MaterialTheme.typography.bodyMedium) }
                    if (note.status.isNotBlank()) NolaBadge(progressStatusText(note.status), tint = progressStatusTint(note.status))
                }
            }
        }
    }
}

@Composable
private fun FocusAndDelegationOverview(
    mainSessionTitle: String,
    isMainRunning: Boolean,
    progress: ConversationProgress?,
    tasks: List<AgentCoreTaskHandle>,
) {
    var selectedFocusTaskId by remember(progress?.conversationId) { mutableStateOf<String?>(null) }
    val activeSubagent = selectedFocusTaskId?.let { id -> tasks.firstOrNull { it.id == id } } ?: tasks.firstOrNull { !it.state.isTerminal }
    val activeTodo = progress?.todos?.firstOrNull { it.status == "in_progress" || it.status == "running" }
        ?: progress?.todos?.firstOrNull { it.status == "pending" }
    val totalTodos = progress?.todos?.size ?: 0
    val completedTodos = progress?.todos?.count { it.status == "completed" || it.status == "done" } ?: 0
    val runningTaskCount = tasks.count { !it.state.isTerminal }
    val taskIds = remember(tasks) { tasks.mapTo(mutableSetOf()) { it.id } }

    val focusEyebrow = stringResource(when {
        activeSubagent?.isDeviceTask == true -> R.string.verify_title
        activeSubagent != null -> R.string.inspector_focus_subagent
        activeTodo != null -> R.string.inspector_focus_plan_step
        else -> R.string.inspector_focus_main_session
    })
    val focusTitle = when {
        activeSubagent != null -> activeSubagent.taskHeading() ?: stringResource(R.string.canonical_running)
        activeTodo != null -> activeTodo.text
        isMainRunning -> mainSessionTitle
        else -> stringResource(R.string.inspector_no_plan)
    }
    val focusSubtitle = activeSubagent?.currentStep?.takeIf { it.isNotBlank() && it != focusTitle }
    val focusStatus = activeSubagent?.state?.wireValue ?: activeTodo?.status ?: "running"

    if (activeSubagent != null || activeTodo != null || (isMainRunning && tasks.isEmpty() && progress?.objective == null)) NolaCard(modifier = Modifier.testTag("inspector.focus.card")) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(if (isMainRunning || runningTaskCount > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline))
            Text(focusEyebrow, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
            NolaBadge(progressStatusText(focusStatus), tint = progressStatusTint(focusStatus))
        }
        Text(focusTitle, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurface)
        if (activeSubagent != null) TaskAssignmentInfo(activeSubagent)
        if (activeSubagent?.awaitingCoordinatorReply == true) {
            WorkerCoordinatorNotice()
        } else {
            focusSubtitle?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2) }
        }
        formatTaskExecutionTarget(activeSubagent?.executionBackend, activeSubagent?.resolvedModel)?.let { TaskExecutionTargetPill(it) }
        val activeProgress = activeSubagent?.progress
        if (activeSubagent != null && activeProgress != null && !activeSubagent.state.isTerminal) {
            LinearProgressIndicator(progress = { activeProgress.toFloat().coerceIn(0f, 1f) }, modifier = Modifier.fillMaxWidth().height(4.dp).clip(RoundedCornerShape(NolaRadius.pill)))
        } else if (totalTodos > 0) {
            LinearProgressIndicator(progress = { completedTodos.toFloat() / totalTodos.coerceAtLeast(1).toFloat() }, modifier = Modifier.fillMaxWidth().height(4.dp).clip(RoundedCornerShape(NolaRadius.pill)))
            Text("$completedTodos / $totalTodos", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }

    if (tasks.isNotEmpty()) NolaCard(modifier = Modifier.testTag("inspector.delegation.tree")) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            NolaSectionTitle(title = stringResource(R.string.inspector_delegation_title), modifier = Modifier.weight(1f))
            if (tasks.isNotEmpty()) NolaBadge(
                if (runningTaskCount > 0) stringResource(R.string.inspector_delegation_running_total, runningTaskCount, tasks.size) else stringResource(R.string.inspector_delegation_total, tasks.size),
                tint = if (runningTaskCount > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Row(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.card)).background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(NolaRadius.card)).padding(12.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(Modifier.size(28.dp).clip(RoundedCornerShape(NolaRadius.sm)).background(NolaDialogTokens.primaryCtaContainerColor)
                .border(0.75.dp, NolaDialogTokens.primaryCtaBorderColor, RoundedCornerShape(NolaRadius.sm)), contentAlignment = Alignment.Center) {
                Text("n", style = MaterialTheme.typography.labelLarge, color = NolaDialogTokens.primaryCtaContentColor)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(stringResource(R.string.inspector_main_session_nola), style = MaterialTheme.typography.labelLarge)
                Text(mainSessionTitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
            }
            NolaBadge(
                stringResource(when { runningTaskCount > 0 -> R.string.inspector_status_coordinating; isMainRunning -> R.string.canonical_running; else -> R.string.inspector_status_ready }),
                tint = if (runningTaskCount > 0 || isMainRunning) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (tasks.isNotEmpty()) Column(Modifier.fillMaxWidth().padding(start = 14.dp, top = 6.dp).border(0.dp, Color.Transparent), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            tasks.forEach { task ->
                val hasParentInList = task.lineage.parentTaskId?.let { it in taskIds && it != task.id } == true
                val isFocused = activeSubagent?.id == task.id
                val primaryLabel = task.taskHeading() ?: stringResource(R.string.canonical_running)
                val secondaryLabel = task.currentStep?.takeIf { it.isNotBlank() && it != primaryLabel }
                    ?: if (!task.isDeviceTask) stringResource(R.string.inspector_delegated_from_main) else null
                Row(Modifier.fillMaxWidth().padding(start = if (hasParentInList) 16.dp else 0.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Box(Modifier.width(12.dp).height(1.5.dp).background(MaterialTheme.colorScheme.outlineVariant))
                    Row(
                        Modifier.weight(1f).clip(RoundedCornerShape(NolaRadius.card))
                            .background(if (isFocused) MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.25f) else MaterialTheme.colorScheme.surface)
                            .border(1.dp, if (isFocused) MaterialTheme.colorScheme.primary else NolaColors.glassBorder, RoundedCornerShape(NolaRadius.card))
                            .clickable(role = Role.Button) { selectedFocusTaskId = task.id }.semantics { this.selected = isFocused }
                            .testTag("inspector.delegation.task.${task.id}").padding(10.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(primaryLabel, style = MaterialTheme.typography.bodyMedium, maxLines = 2)
                            TaskAssignmentInfo(task)
                            if (task.awaitingCoordinatorReply) {
                                Text(
                                    stringResource(R.string.verify_waiting_for_coordinator),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurface,
                                )
                            } else if (secondaryLabel != null) {
                                Text(secondaryLabel, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2)
                            }
                            formatTaskExecutionTarget(task.executionBackend, task.resolvedModel)?.let { TaskExecutionTargetPill(it) }
                            task.progress?.takeIf { !task.state.isTerminal }?.let { p ->
                                LinearProgressIndicator({ p.toFloat().coerceIn(0f, 1f) }, Modifier.fillMaxWidth().padding(top = 4.dp).height(3.dp).clip(RoundedCornerShape(NolaRadius.pill)))
                            }
                        }
                        NolaBadge(progressStatusText(task.state.wireValue), tint = progressStatusTint(task.state.wireValue))
                    }
                }
            }
        }
    }
}

@Composable
private fun progressStatusText(status: String): String = when (status.trim().lowercase()) {
    "executing", "running", "in_progress" -> stringResource(R.string.canonical_running)
    "completed", "succeeded", "done" -> stringResource(R.string.canonical_completed)
    "verified" -> stringResource(R.string.inspector_state_verified)
    "scheduled" -> stringResource(R.string.inspector_state_scheduled)
    "sealed" -> stringResource(R.string.canonical_sealed)
    "interrupted" -> stringResource(R.string.goal_step_interrupted)
    "awaiting_audit" -> stringResource(R.string.goal_step_review_pending)
    "audited" -> stringResource(R.string.goal_step_reviewed)
    "cancelled", "canceled", "stopped" -> stringResource(R.string.canonical_cancelled)
    "failed" -> stringResource(R.string.canonical_failed)
    "paused", "suspended" -> stringResource(R.string.scheduled_paused)
    "pending", "queued", "planned" -> stringResource(R.string.canonical_pending)
    "waiting", "needs_user", "waiting_input", "retry_waiting" -> stringResource(R.string.goal_needs_user)
    "waiting_permission" -> stringResource(R.string.canonical_waiting_permission)
    else -> stringResource(R.string.chat_cache_unknown)
}

@Composable
private fun progressStatusTint(status: String): Color = when (status.trim().lowercase()) {
    "completed", "succeeded", "audited", "sealed" -> NolaColors.success
    "executing", "running", "in_progress" -> MaterialTheme.colorScheme.primary
    "failed" -> MaterialTheme.colorScheme.error
    "waiting", "needs_user", "waiting_input", "waiting_permission", "awaiting_audit", "interrupted", "retry_waiting" -> NolaColors.warning
    else -> MaterialTheme.colorScheme.onSurfaceVariant
}

@Composable
internal fun ProgressItems(title: String, entries: List<ConversationProgressItem>) {
    if (entries.isEmpty()) return
    NolaCard {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            NolaSectionTitle(title = title, modifier = Modifier.weight(1f))
            NolaBadge(stringResource(R.string.inspector_completed_count, entries.count { it.status == "completed" }, entries.size), tint = MaterialTheme.colorScheme.primary)
        }
        entries.forEachIndexed { index, item ->
            if (index > 0) HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            val tint = progressStatusTint(item.status)
            val icon = when (item.status) {
                "completed", "succeeded", "audited" -> NolaIcons.CheckCircle
                "executing", "running" -> NolaIcons.Clock
                else -> NolaIcons.Circle
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Icon(icon, null, tint = tint, modifier = Modifier.padding(top = 2.dp).size(18.dp))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(item.text, style = MaterialTheme.typography.bodyMedium)
                    NolaBadge(progressStatusText(item.status), tint = tint)
                }
            }
        }
    }
}

@Composable
internal fun ConversationResourcesPanel(
    state: ChatUiState,
    onClose: () -> Unit,
    selectedPreview: AndroidInlinePreviewRequest? = null,
    onSelectPreview: (AndroidInlinePreviewRequest?) -> Unit = {},
    onOpenOriginal: ((OriginalRequest) -> Unit)? = null,
    openingId: String? = null,
) {
    val context = LocalContext.current
    var localPreview by remember(state.conversationId) { mutableStateOf<AndroidInlinePreviewRequest?>(null) }
    LaunchedEffect(selectedPreview) { if (selectedPreview == null) localPreview = null }
    val activePreview = selectedPreview ?: localPreview
    val setPreview: (AndroidInlinePreviewRequest?) -> Unit = { localPreview = it; onSelectPreview(it) }

    if (activePreview != null) {
        InlineResourcePreview(context, activePreview) { setPreview(null) }
        return
    }

    val messages = state.messages.filter { it.conversationId == state.conversationId }
    fun resourceParts(message: ConversationMessage) = message.canonicalParts.filter {
        it is ConversationProjectionV1.Part.Source || it is ConversationProjectionV1.Part.Citation ||
            (message.role != ChatRole.user && it is ConversationProjectionV1.Part.Attachment)
    }
    val parts = messages.flatMap(::resourceParts)
    val sources = messages.flatMap { decodeAnswerSourcesFromMeta(it.meta) }.distinctBy { it.id }
    val attachments = messages.flatMap { message ->
        message.userAttachments().map { message to it }
    }.distinctBy { it.second.original?.attachmentId ?: it.second.uri }
    val selectedDataSources = state.dataSources.filter { it.id in state.selectedDataSourceIds }
    Column(Modifier.fillMaxSize().testTag("inspector.resources.list")) {
        NolaTopAppBar(title = stringResource(R.string.inspector_resources), onBack = onClose)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (parts.isEmpty() && sources.isEmpty() && attachments.isEmpty() && selectedDataSources.isEmpty()) {
                NolaEmptyState(icon = NolaIcons.Folder, title = stringResource(R.string.inspector_no_resources))
            }
            if (parts.isNotEmpty() || sources.isNotEmpty()) {
                NolaCard {
                    NolaSectionTitle(icon = NolaIcons.Folder, title = stringResource(R.string.chat_sources_title))
                    messages.forEach { message ->
                        key(message.conversationId, message.id) {
                            val messageParts = resourceParts(message)
                            if (messageParts.isNotEmpty()) CanonicalPartReaderBoundary(message.conversationId, message.id, messageParts) { onReadText ->
                                CanonicalSourceCards(messageParts, onReadText)
                            }
                        }
                    }
                    if (sources.isNotEmpty()) AnswerSourcesList(sources)
                }
            }
            if (attachments.isNotEmpty()) {
                NolaCard {
                    NolaSectionTitle(icon = NolaIcons.Attach, title = stringResource(R.string.inspector_resources))
                    attachments.forEachIndexed { index, (message, attachment) ->
                        if (index > 0) HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                        val canOpen = if (attachment.original != null) onOpenOriginal != null else canPreviewAttachmentUri(attachment.uri)
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(enabled = canOpen, role = Role.Button) {
                                if (attachment.original != null) {
                                    onOpenOriginal?.invoke(OriginalRequest(message, attachment.original))
                                    return@clickable
                                }
                                when (resolveAttachmentPreviewTarget(attachment.uri, hasInlineInspector = true)) {
                                    AttachmentPreviewTarget.InlineInspector -> setPreview(AndroidInlinePreviewRequest(attachment.uri, attachment.mimeType, attachment.name, attachment.sizeBytes))
                                    AttachmentPreviewTarget.ExternalBrowser -> openAttachmentPreview(context, attachment.uri, attachment.mimeType, attachment.name)
                                    AttachmentPreviewTarget.Unsupported -> Unit
                                }
                            },
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(attachment.name, style = MaterialTheme.typography.bodyMedium,
                                color = if (canOpen) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
                            if (openingId != null && openingId == attachment.original?.attachmentId) {
                                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                            } else if (attachment.sizeLabel.isNotEmpty()) {
                                NolaBadge(attachment.sizeLabel, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
            }
            if (selectedDataSources.isNotEmpty()) {
                NolaCard {
                    NolaSectionTitle(icon = NolaConcepts.Sources, title = stringResource(R.string.data_sources_screen_title))
                    selectedDataSources.forEachIndexed { index, source ->
                        if (index > 0) HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                        Text(source.name, style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
        }
    }
}

@Composable
private fun InlineResourcePreview(context: Context, activePreview: AndroidInlinePreviewRequest, onBack: () -> Unit) {
    var previewBitmap by remember(activePreview.uri, activePreview.mimeType) { mutableStateOf<Bitmap?>(null) }
    // Compose may still draw a published page after recomposition. Let the last
    // reference to the image release its pixels instead of recycling them here.
    var previewPdfPages by remember(activePreview.uri, activePreview.mimeType) { mutableStateOf<List<ImageBitmap>>(emptyList()) }
    var previewText by remember(activePreview.uri, activePreview.mimeType) { mutableStateOf<String?>(null) }
    var loadingPreview by remember(activePreview.uri, activePreview.mimeType) { mutableStateOf(true) }
    LaunchedEffect(activePreview.uri, activePreview.mimeType) {
        loadingPreview = true; previewBitmap = null; previewPdfPages = emptyList(); previewText = null
        when {
            isImagePreviewUri(activePreview.uri, activePreview.mimeType) -> previewBitmap = loadArtifactImageBitmap(context, activePreview.uri)
            isPdfPreviewUri(activePreview.uri, activePreview.mimeType) -> {
                previewPdfPages = loadPdfPreviewPages(context, activePreview.uri)
                if (previewPdfPages.isEmpty()) previewText = loadAttachmentPreviewText(context, activePreview.uri, activePreview.mimeType)
            }
            else -> previewText = loadAttachmentPreviewText(context, activePreview.uri, activePreview.mimeType)
        }
        loadingPreview = false
    }
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).testTag("inspector.inline.preview")) {
        NolaTopAppBar(title = activePreview.title, onBack = onBack) {
            IconButton(
                onClick = { openAttachmentPreview(context, activePreview.uri, activePreview.mimeType, activePreview.title) },
                modifier = Modifier.size(48.dp),
            ) { Icon(NolaIcons.External, activePreview.title, tint = MaterialTheme.colorScheme.onSurface) }
        }
        HorizontalDivider(thickness = 0.5.dp, color = NolaColors.hairlineBorder)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 32.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (loadingPreview) LinearProgressIndicator(Modifier.fillMaxWidth())
            val currentBitmap = previewBitmap
            val currentText = previewText
            when {
                previewPdfPages.isNotEmpty() -> previewPdfPages.forEachIndexed { idx, pageBitmap ->
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Box(Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.card)).background(Color.White).border(1.dp, NolaColors.glassBorder, RoundedCornerShape(NolaRadius.card)), contentAlignment = Alignment.Center) {
                            Image(pageBitmap, "${activePreview.title} (${idx + 1})", Modifier.fillMaxWidth(), contentScale = ContentScale.FillWidth)
                        }
                        Text("${idx + 1} / ${previewPdfPages.size}", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.align(Alignment.End))
                    }
                }
                currentBitmap != null -> Box(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.card)).background(MaterialTheme.colorScheme.surfaceContainerHigh)
                        .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(NolaRadius.card)).padding(12.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Image(currentBitmap.asImageBitmap(), activePreview.title, Modifier.fillMaxWidth().heightIn(min = 160.dp, max = 460.dp).clip(RoundedCornerShape(NolaRadius.md)), contentScale = ContentScale.Fit)
                }
                currentText != null -> com.nola.ui.components.CodeDirection {
                    Box(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.card)).background(MaterialTheme.colorScheme.surfaceContainerHigh)
                            .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(NolaRadius.card)).horizontalScroll(rememberScrollState()).padding(14.dp),
                    ) {
                        SelectionContainer { Text(currentText, style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace), color = MaterialTheme.colorScheme.onSurface, softWrap = false) }
                    }
                }
                !loadingPreview -> NolaCard {
                    Text(activePreview.title, style = MaterialTheme.typography.titleSmall)
                    val detail = listOf(
                        attachmentTypeLabel(activePreview.title, activePreview.mimeType),
                        attachmentSizeLabel(activePreview.sizeBytes),
                    ).filter(String::isNotBlank).joinToString(" · ")
                    if (detail.isNotBlank()) Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    TextButton(onClick = { openAttachmentPreview(context, activePreview.uri, activePreview.mimeType, activePreview.title) }, modifier = Modifier.heightIn(min = 48.dp)) {
                        Text(stringResource(R.string.intelligence_view))
                    }
                }
            }
        }
    }
}

private fun isPdfPreviewUri(uri: String, mimeType: String?): Boolean =
    mimeType?.equals("application/pdf", true) == true || uri.substringBefore('?').endsWith(".pdf", true)

private suspend fun loadPdfPreviewPages(context: Context, rawUri: String, maxPages: Int = 6): List<ImageBitmap> = withContext(Dispatchers.IO) {
    val parsed = Uri.parse(rawUri)
    val pfd = when (parsed.scheme?.lowercase()) {
        "content" -> runCatching { context.contentResolver.openFileDescriptor(parsed, "r") }.getOrNull()
        "file", null -> File(parsed.path ?: rawUri).takeIf { it.isFile }?.let {
            runCatching { ParcelFileDescriptor.open(it, ParcelFileDescriptor.MODE_READ_ONLY) }.getOrNull()
        }
        else -> null
    } ?: return@withContext emptyList()
    pfd.use { descriptor ->
        try {
            PdfRenderer(descriptor).use { renderer ->
                List(renderer.pageCount.coerceAtMost(maxPages)) { i ->
                    currentCoroutineContext().ensureActive()
                    renderer.openPage(i).use { page ->
                        val targetW = 800
                        val targetH = ((page.height.toFloat() / page.width.coerceAtLeast(1).toFloat()) * targetW).toInt().coerceIn(200, 1800)
                        Bitmap.createBitmap(targetW, targetH, Bitmap.Config.ARGB_8888).apply {
                            eraseColor(android.graphics.Color.WHITE)
                            page.render(this, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                        }.asImageBitmap()
                    }
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            emptyList()
        }
    }
}

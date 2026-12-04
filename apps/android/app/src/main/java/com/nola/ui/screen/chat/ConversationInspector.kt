package com.nola.ui.screen.chat

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Checklist
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.OpenInNew
import androidx.compose.material.icons.filled.RadioButtonUnchecked
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.Storage
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.repository.ConversationProgress
import com.nola.data.repository.ConversationProgressRepository
import com.nola.data.repository.ConversationProgressItem
import com.nola.ui.components.NolaBadge
import com.nola.ui.components.NolaCard
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaSectionTitle
import com.nola.ui.components.NolaTopAppBar
import kotlinx.coroutines.launch
import kotlinx.serialization.json.*
import androidx.compose.runtime.saveable.rememberSaveable
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

internal enum class ConversationInspector(val label: Int) {
    Progress(R.string.inspector_progress), Resources(R.string.inspector_resources), Settings(R.string.inspector_settings)
}

internal fun toggleInspector(current: ConversationInspector?, target: ConversationInspector): ConversationInspector? = target.takeUnless { it == current }

@Composable
internal fun ConversationInspectorButtons(selected: ConversationInspector?, select: (ConversationInspector) -> Unit) {
    Row {
        ConversationInspector.entries.forEach { item ->
            IconButton(
                onClick = { select(item) },
                modifier = Modifier.size(48.dp).semantics { this.selected = selected == item },
                colors = IconButtonDefaults.iconButtonColors(
                    containerColor = if (selected == item) MaterialTheme.colorScheme.primaryContainer else androidx.compose.ui.graphics.Color.Transparent
                )
            ) {
                Icon(when(item) {
                    ConversationInspector.Progress -> Icons.Filled.Checklist
                    ConversationInspector.Resources -> Icons.Filled.FolderOpen
                    ConversationInspector.Settings -> Icons.Filled.Tune
                }, stringResource(item.label), Modifier.size(20.dp),
                    tint = if (selected == item) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ConversationProgressPanel(
    state: ChatUiState,
    load: suspend (String) -> ConversationProgress,
    pendingControl: suspend (String) -> Boolean,
    submitControl: suspend (String, JsonObject?) -> ConversationProgress,
    onClose: () -> Unit,
    discardControl: suspend (String) -> Unit = {},
    initialObjective: String = "",
    expertChildren: @Composable (String) -> Unit = {}
) {
    val owner = state.conversationId
    val host = state.executionHostBinding
    var value by remember(owner, host) { mutableStateOf<ConversationProgress?>(null) }
    var failed by remember(owner, host) { mutableStateOf(false) }
    var loading by remember(owner, host) { mutableStateOf(owner != null) }
    val scope = rememberCoroutineScope()
    var objective by rememberSaveable(owner) { mutableStateOf(initialObjective) }
    LaunchedEffect(initialObjective) {
        if (initialObjective.isNotBlank()) objective = initialObjective
    }
    var constraintsText by rememberSaveable(owner) { mutableStateOf("") }
    var pending by remember(owner, host) { mutableStateOf(false) }
    var submitting by remember(owner, host) { mutableStateOf(false) }
    var cancelRequest by remember(owner, host) { mutableStateOf<JsonObject?>(null) }
    val operationFailedMessage = stringResource(R.string.goal_operation_failed)
    var controlError by remember(owner, host) { mutableStateOf<String?>(null) }
    fun submit(action: String?, prepared: JsonObject? = null) {
        if (submitting || (action == "start" && objective.isBlank())) return
        val capturedOwner = owner ?: return
        val observed = value?.goalControl?.takeUnless { action == "start" }
        val parsedConstraints = if (action == "start") {
            constraintsText.split('\n', ',').map { it.trim() }.filter { it.isNotEmpty() }
        } else {
            emptyList()
        }
        val control = prepared ?: action?.let {
            com.nola.data.local.remoteGoalControlInput(java.util.UUID.randomUUID().toString(), it,
                observed?.goalId, observed?.controlToken, if (it == "start") objective else "", parsedConstraints)
        }
        submitting = true; controlError = null
        scope.launch {
            try { value = submitControl(capturedOwner, control) }
            catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
            catch (error: Exception) { controlError = error.message?.takeIf { it.isNotBlank() } ?: operationFailedMessage }
            finally {
                try { pending = pendingControl(capturedOwner) }
                catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                catch (_: Exception) { pending = true; controlError = operationFailedMessage }
                finally { submitting = false }
            }
        }
    }
    var refresh by remember(owner, host) { mutableIntStateOf(0) }
    LaunchedEffect(owner, host, refresh, state.agentCoreSnapshot?.iteration, state.coreTaskProjection.revision) {
        failed = false; loading = owner != null
        if (owner != null) {
            try {
                value = load(owner)
                pending = pendingControl(owner)
            } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
            catch (_: Exception) { failed = true }
        } else {
            value = null
        }
        loading = false
    }
    // A paired Host may acknowledge the command before its worker applies it.
    // Follow the original receipt while this panel is visible, without sending another control.
    LaunchedEffect(owner, host, pending, submitting) {
        if (owner == null || host == null || !pending || submitting) return@LaunchedEffect
        for (delayMillis in listOf(500L, 1_000L, 2_000L, 4_000L, 6_000L, 8_000L, 10_000L, 12_000L, 15_000L)) {
            kotlinx.coroutines.delay(delayMillis)
            try {
                value = load(owner)
                pending = pendingControl(owner)
                if (!pending) {
                    controlError = null
                    return@LaunchedEffect
                }
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                pending = try { pendingControl(owner) }
                catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                catch (_: Exception) { true }
                controlError = failure.message ?: operationFailedMessage
                return@LaunchedEffect
            }
        }
    }
    cancelRequest?.let { observed ->
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { cancelRequest = null },
            title = { Text(stringResource(R.string.goal_cancel)) },
            text = { Text(stringResource(R.string.goal_cancel_explanation)) },
            confirmButton = {
                Button(
                    onClick = { cancelRequest = null; submit("cancel", observed) },
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaDestructiveButtonColors(),
                    border = com.nola.ui.components.nolaDestructiveButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) { Text(stringResource(R.string.goal_cancel)) }
            },
            dismissButton = { TextButton(onClick = { cancelRequest = null }) { Text(stringResource(R.string.common_cancel)) } }
        )
    }
    Column(Modifier.fillMaxSize()) {
        NolaTopAppBar(title = stringResource(R.string.inspector_progress), onBack = onClose) {
            IconButton(onClick = { refresh++ }, enabled = !loading) { Icon(Icons.Filled.Refresh, stringResource(R.string.common_refresh)) }
        }
        Column(Modifier.weight(1f).imePadding().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (loading || submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (failed) {
                Text(stringResource(R.string.inspector_progress_unavailable), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = { refresh++ }) { Text(stringResource(R.string.common_refresh)) }
            }
            val hostList = state.hostTaskList?.takeIf { it.conversationId == owner && (host != null || state.currentModel?.source == com.nola.domain.model.ModelInfo.ModelSource.WebHost) }
            val displayedProjection = hostList?.projection ?: state.coreTaskProjection
            val displayedProgress = value?.let { progress -> hostList?.planRows?.let { progress.copy(todos = it) } ?: progress }
            val activeTasks = displayedProjection.orderedTasks.filter {
                owner != null && (
                    it.ownerSessionId.isBlank() ||
                        it.ownerSessionId == displayedProjection.sessionId ||
                        it.ownerSessionId == owner
                )
            }
            if (owner != null) {
                FocusAndDelegationOverview(
                    mainSessionTitle = state.conversations.firstOrNull { it.id == owner }?.title?.takeIf { it.isNotBlank() } ?: "Nola",
                    isMainRunning = state.processingState != com.nola.domain.model.ProcessingState.Idle || state.activeResponseId != null,
                    progress = displayedProgress,
                    tasks = activeTasks,
                )
            }
            displayedProgress?.let { progress ->
                if (host != null || state.currentModel?.source != com.nola.domain.model.ModelInfo.ModelSource.WebHost) {
                    controlError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                    if (pending) {
                        Text(stringResource(R.string.goal_operation_pending))
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            TextButton(onClick = { submit(null) }, enabled = !submitting) {
                                Text(stringResource(R.string.goal_operation_retry))
                            }
                            TextButton(
                                onClick = {
                                    val capturedOwner = owner ?: return@TextButton
                                    submitting = true
                                    controlError = null
                                    scope.launch {
                                        try {
                                            discardControl(capturedOwner)
                                            pending = pendingControl(capturedOwner)
                                        } catch (cancelled: kotlinx.coroutines.CancellationException) {
                                            throw cancelled
                                        } catch (error: Exception) {
                                            controlError = error.message?.takeIf { it.isNotBlank() } ?: operationFailedMessage
                                        } finally {
                                            submitting = false
                                        }
                                    }
                                },
                                enabled = !submitting
                            ) {
                                Text(stringResource(R.string.goal_discard_pending))
                            }
                        }
                    } else if (
                        progress.status == null ||
                        (progress.status in setOf("completed", "failed", "cancelled") && progress.goalControl?.canResume != true)
                    ) {
                        Text(stringResource(R.string.goal_guidance), color = MaterialTheme.colorScheme.onSurfaceVariant)
                        OutlinedTextField(value = objective, onValueChange = { objective = it },
                            label = { Text(stringResource(R.string.goal_objective)) },
                            placeholder = { Text(stringResource(R.string.goal_example)) }, minLines = 3, maxLines = 8,
                            enabled = !submitting, modifier = Modifier.fillMaxWidth())
                        OutlinedTextField(
                            value = constraintsText,
                            onValueChange = { constraintsText = it },
                            label = { Text(stringResource(R.string.goal_constraints)) },
                            placeholder = { Text(stringResource(R.string.goal_constraints_hint)) },
                            minLines = 1,
                            maxLines = 4,
                            enabled = !submitting,
                            modifier = Modifier.fillMaxWidth()
                        )
                        val startEnabled = !submitting && objective.isNotBlank()
                        Button(
                            onClick = { submit("start") },
                            enabled = startEnabled,
                            shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                            colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                            border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = startEnabled),
                            elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                            modifier = Modifier.heightIn(min = 46.dp),
                        ) {
                            Text(stringResource(R.string.goal_start))
                        }
                    } else {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            if (progress.goalControl?.canPause == true) TextButton(onClick = { submit("pause") }, enabled = !submitting) { Text(stringResource(R.string.goal_pause)) }
                            if (progress.goalControl?.canResume == true) TextButton(onClick = { submit("resume") }, enabled = !submitting) { Text(stringResource(R.string.goal_resume)) }
                            if (progress.goalControl?.canCancel == true) TextButton(onClick = {
                                progress.goalControl?.let { observed ->
                                    cancelRequest = com.nola.data.local.remoteGoalControlInput(java.util.UUID.randomUUID().toString(), "cancel",
                                        observed.goalId, observed.controlToken, "")
                                }
                            }, enabled = !submitting) { Text(stringResource(R.string.goal_cancel)) }
                        }
                    }
                }
                if (progress.objective != null || progress.status != null || progress.latestContractRun != null || progress.nextWakeAtEpochMs != null) {
                    NolaCard {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            progress.objective?.let {
                                Text(it, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                            }
                            progress.status?.let {
                                NolaBadge(text = progressStatusText(it), tint = progressStatusTint(it))
                            }
                        }
                        progress.latestContractRun?.let { run ->
                            Column(
                                Modifier.testTag("goal.contract.${run.runId}"),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                NolaSectionTitle(title = stringResource(R.string.goal_latest_step))
                                if (run.objective.isNotBlank() && run.objective != progress.objective) {
                                    Text(run.objective, style = MaterialTheme.typography.bodyMedium)
                                }
                                NolaBadge(text = progressStatusText(run.status), tint = progressStatusTint(run.status))
                            }
                        }
                        val additionalConstraints = progress.constraints.filterNot { constraint -> progress.requirements.any { it.text == constraint } }
                        if (additionalConstraints.isNotEmpty()) {
                            NolaSectionTitle(title = stringResource(R.string.goal_saved_constraints))
                            for (constraint in additionalConstraints) {
                                Text(constraint, style = MaterialTheme.typography.bodyMedium)
                            }
                        }
                        progress.nextWakeAtEpochMs?.let { wakeMs ->
                            val formattedWake = remember(wakeMs) {
                                java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.SHORT, java.text.DateFormat.SHORT)
                                    .format(java.util.Date(wakeMs))
                            }
                            Text(
                                stringResource(R.string.goal_next_wake_format, formattedWake),
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                    }
                }
                if (progress.requirements.isEmpty() && progress.todos.isEmpty()) Text(stringResource(R.string.inspector_no_plan), color = MaterialTheme.colorScheme.onSurfaceVariant)
                ProgressItems(stringResource(R.string.inspector_requirements), progress.requirements)
                ProgressItems(stringResource(R.string.inspector_plan), progress.todos)
            }
            if (owner == null) Text(stringResource(R.string.inspector_conversation_needed))
            else expertChildren(owner)
        }
    }
}

@Composable
private fun FocusAndDelegationOverview(
    mainSessionTitle: String,
    isMainRunning: Boolean,
    progress: ConversationProgress?,
    tasks: List<com.nola.core.AgentCoreTaskHandle>,
) {
    var selectedFocusTaskId by remember(tasks.map { it.id }) { mutableStateOf<String?>(null) }
    val activeSubagent = selectedFocusTaskId?.let { id -> tasks.firstOrNull { it.id == id } }
        ?: tasks.firstOrNull { !it.state.isTerminal }
    val activeTodo = progress?.todos?.firstOrNull { it.status == "in_progress" || it.status == "running" }
        ?: progress?.todos?.firstOrNull { it.status == "pending" }
    val totalTodos = progress?.todos?.size ?: 0
    val completedTodos = progress?.todos?.count { it.status == "completed" || it.status == "done" } ?: 0
    val runningTaskCount = tasks.count { !it.state.isTerminal }
    val taskIds = remember(tasks) { tasks.mapTo(mutableSetOf()) { it.id } }

    val focusEyebrow = when {
        activeSubagent != null -> stringResource(R.string.inspector_focus_subagent)
        activeTodo != null -> stringResource(R.string.inspector_focus_plan_step)
        progress?.objective != null -> stringResource(R.string.inspector_focus_goal)
        else -> stringResource(R.string.inspector_focus_main_session)
    }
    val focusTitle = when {
        activeSubagent != null -> activeSubagent.displayTitle ?: stringResource(R.string.canonical_running)
        activeTodo != null -> activeTodo.text
        progress?.objective != null -> progress.objective
        isMainRunning -> mainSessionTitle
        else -> stringResource(R.string.inspector_no_plan)
    }
    val focusSubtitle = activeSubagent?.currentStep
        ?.takeIf { it.isNotBlank() && it != focusTitle }
    val focusStatus = when {
        activeSubagent != null -> activeSubagent.state.wireValue
        activeTodo != null -> activeTodo.status
        progress?.status != null -> progress.status
        isMainRunning -> "running"
        else -> "pending"
    }

    // 1. Current Focus Card
    NolaCard(modifier = Modifier.testTag("inspector.focus.card")) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(8.dp)
                    .clip(androidx.compose.foundation.shape.CircleShape)
                    .background(if (isMainRunning || runningTaskCount > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline),
            )
            Text(
                focusEyebrow,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
            )
            NolaBadge(text = progressStatusText(focusStatus), tint = progressStatusTint(focusStatus))
        }
        Text(
            focusTitle,
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurface,
        )
        if (focusSubtitle != null) {
            Text(
                focusSubtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
            )
        }
        val activeSubagentProgress = activeSubagent?.progress
        if (activeSubagent != null && activeSubagentProgress != null && !activeSubagent.state.isTerminal) {
            LinearProgressIndicator(
                progress = { activeSubagentProgress.toFloat().coerceIn(0f, 1f) },
                modifier = Modifier.fillMaxWidth().height(4.dp).clip(RoundedCornerShape(99.dp)),
            )
        } else if (totalTodos > 0) {
            LinearProgressIndicator(
                progress = { completedTodos.toFloat() / totalTodos.coerceAtLeast(1).toFloat() },
                modifier = Modifier.fillMaxWidth().height(4.dp).clip(RoundedCornerShape(99.dp)),
            )
            Text(
                "$completedTodos / $totalTodos",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }

    // 2. Main Session ↔ Subagent Delegation Tree
    if (tasks.isNotEmpty() || isMainRunning) {
        NolaCard(modifier = Modifier.testTag("inspector.delegation.tree")) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                NolaSectionTitle(title = stringResource(R.string.inspector_delegation_title), modifier = Modifier.weight(1f))
                if (tasks.isNotEmpty()) {
                    NolaBadge(
                        text = if (runningTaskCount > 0) {
                            stringResource(R.string.inspector_delegation_running_total, runningTaskCount, tasks.size)
                        } else {
                            stringResource(R.string.inspector_delegation_total, tasks.size)
                        },
                        tint = if (runningTaskCount > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            // Main Session Root Node
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(20.dp))
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                    .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(20.dp))
                    .padding(12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(28.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .background(com.nola.ui.components.NolaDialogTokens.primaryCtaContainerColor)
                        .border(0.75.dp, com.nola.ui.components.NolaDialogTokens.primaryCtaBorderColor, RoundedCornerShape(8.dp)),
                    contentAlignment = Alignment.Center,
                ) {
                    Text("n", style = MaterialTheme.typography.labelLarge, color = com.nola.ui.components.NolaDialogTokens.primaryCtaContentColor)
                }
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(stringResource(R.string.inspector_main_session_nola), style = MaterialTheme.typography.labelLarge)
                    Text(
                        mainSessionTitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                    )
                }
                NolaBadge(
                    text = when {
                        runningTaskCount > 0 -> stringResource(R.string.inspector_status_coordinating)
                        isMainRunning -> stringResource(R.string.canonical_running)
                        else -> stringResource(R.string.inspector_status_ready)
                    },
                    tint = if (runningTaskCount > 0 || isMainRunning) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            // Delegated Subagent Child Branches
            if (tasks.isNotEmpty()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 14.dp, top = 6.dp)
                        .border(0.dp, Color.Transparent),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    tasks.forEach { task ->
                        val hasParentInList = task.lineage.parentTaskId?.let { it in taskIds && it != task.id } == true
                        val isFocused = activeSubagent?.id == task.id
                        val primaryLabel = task.displayTitle ?: stringResource(R.string.canonical_running)
                        val secondaryLabel = task.currentStep
                            ?.takeIf { it.isNotBlank() && it != primaryLabel }
                            ?: stringResource(R.string.inspector_delegated_from_main)
                        val taskProgress = task.progress
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(start = if (hasParentInList) 16.dp else 0.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .width(12.dp)
                                    .height(1.5.dp)
                                    .background(MaterialTheme.colorScheme.outlineVariant),
                            )
                            Row(
                                modifier = Modifier
                                    .weight(1f)
                                    .clip(RoundedCornerShape(20.dp))
                                    .background(
                                        if (isFocused) {
                                            MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.25f)
                                        } else {
                                            MaterialTheme.colorScheme.surface
                                        },
                                    )
                                    .border(
                                        width = 1.dp,
                                        color = if (isFocused) MaterialTheme.colorScheme.primary else NolaColors.glassBorder,
                                        shape = RoundedCornerShape(20.dp),
                                    )
                                    .clickable(role = Role.Button) { selectedFocusTaskId = task.id }
                                    .semantics { this.selected = isFocused }
                                    .testTag("inspector.delegation.task.${task.id}")
                                    .padding(10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(
                                        primaryLabel,
                                        style = MaterialTheme.typography.bodyMedium,
                                        maxLines = 2,
                                    )
                                    Text(
                                        secondaryLabel,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 2,
                                    )
                                    if (taskProgress != null && !task.state.isTerminal) {
                                        LinearProgressIndicator(
                                            progress = { taskProgress.toFloat().coerceIn(0f, 1f) },
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .padding(top = 4.dp)
                                                .height(3.dp)
                                                .clip(RoundedCornerShape(99.dp)),
                                        )
                                    }
                                }
                                NolaBadge(
                                    text = progressStatusText(task.state.wireValue),
                                    tint = progressStatusTint(task.state.wireValue),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun progressStatusText(status: String): String = when (status.trim().lowercase()) {
    "executing", "running", "in_progress" -> stringResource(R.string.canonical_running)
    "completed", "succeeded" -> stringResource(R.string.canonical_completed)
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
    else -> status.replace('_', ' ').trim().replaceFirstChar { it.uppercase() }
        .ifBlank { stringResource(R.string.chat_cache_unknown) }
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
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            NolaSectionTitle(title = title, modifier = Modifier.weight(1f))
            NolaBadge(
                text = stringResource(R.string.inspector_completed_count, entries.count { it.status == "completed" }, entries.size),
                tint = MaterialTheme.colorScheme.primary,
            )
        }
        entries.forEachIndexed { index, item ->
            if (index > 0) HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            val tint = progressStatusTint(item.status)
            val icon = when (item.status) {
                "completed", "succeeded", "audited" -> Icons.Filled.CheckCircle
                "executing", "running" -> Icons.Filled.Schedule
                else -> Icons.Filled.RadioButtonUnchecked
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.padding(top = 2.dp).size(18.dp))
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(item.text, style = MaterialTheme.typography.bodyMedium)
                    NolaBadge(text = progressStatusText(item.status), tint = tint)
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
) {
    val context = LocalContext.current
    var localPreview by remember(state.conversationId) { mutableStateOf<AndroidInlinePreviewRequest?>(null) }
    LaunchedEffect(selectedPreview) {
        if (selectedPreview == null) localPreview = null
    }
    val activePreview = selectedPreview ?: localPreview
    val setPreview: (AndroidInlinePreviewRequest?) -> Unit = { next ->
        localPreview = next
        onSelectPreview(next)
    }

    if (activePreview != null) {
        var previewBitmap by remember(activePreview.uri, activePreview.mimeType) { mutableStateOf<android.graphics.Bitmap?>(null) }
        var previewPdfPages by remember(activePreview.uri, activePreview.mimeType) { mutableStateOf<List<android.graphics.Bitmap>>(emptyList()) }
        var previewText by remember(activePreview.uri, activePreview.mimeType) { mutableStateOf<String?>(null) }
        var loadingPreview by remember(activePreview.uri, activePreview.mimeType) { mutableStateOf(true) }
        DisposableEffect(previewPdfPages) {
            onDispose {
                previewPdfPages.forEach { bitmap ->
                    if (!bitmap.isRecycled) bitmap.recycle()
                }
            }
        }
        LaunchedEffect(activePreview.uri, activePreview.mimeType) {
            loadingPreview = true
            previewBitmap = null
            previewPdfPages = emptyList()
            previewText = null
            if (isImagePreviewUri(activePreview.uri, activePreview.mimeType)) {
                previewBitmap = loadArtifactImageBitmap(context, activePreview.uri)
            } else if (isPdfPreviewUri(activePreview.uri, activePreview.mimeType)) {
                previewPdfPages = loadPdfPreviewPages(context, activePreview.uri)
                if (previewPdfPages.isEmpty()) {
                    previewText = loadAttachmentPreviewText(context, activePreview.uri, activePreview.mimeType)
                }
            } else {
                previewText = loadAttachmentPreviewText(context, activePreview.uri, activePreview.mimeType)
            }
            loadingPreview = false
        }
        Column(
            Modifier
                .fillMaxSize()
                .background(MaterialTheme.colorScheme.background)
                .testTag("inspector.inline.preview")
        ) {
            NolaTopAppBar(
                title = activePreview.title,
                onBack = { setPreview(null) },
            ) {
                IconButton(
                    onClick = {
                        openAttachmentPreview(context, activePreview.uri, activePreview.mimeType, activePreview.title)
                    },
                    modifier = Modifier.size(48.dp),
                ) {
                    Icon(
                        Icons.Filled.OpenInNew,
                        contentDescription = activePreview.title,
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
                }
            }
            HorizontalDivider(thickness = 0.5.dp, color = NolaColors.hairlineBorder)
            Column(
                Modifier
                    .weight(1f)
                    .verticalScroll(rememberScrollState())
                    .padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 32.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (loadingPreview) {
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
                if (previewPdfPages.isNotEmpty()) {
                    previewPdfPages.forEachIndexed { pageIdx, pageBitmap ->
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(20.dp))
                                    .background(androidx.compose.ui.graphics.Color.White)
                                    .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(20.dp)),
                                contentAlignment = Alignment.Center,
                            ) {
                                Image(
                                    bitmap = pageBitmap.asImageBitmap(),
                                    contentDescription = "${activePreview.title} (${pageIdx + 1})",
                                    modifier = Modifier.fillMaxWidth(),
                                    contentScale = androidx.compose.ui.layout.ContentScale.FillWidth,
                                )
                            }
                            Text(
                                text = "${pageIdx + 1} / ${previewPdfPages.size}",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.align(Alignment.End),
                            )
                        }
                    }
                } else {
                    previewBitmap?.let { bitmap ->
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(20.dp))
                                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                                .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(20.dp))
                                .padding(12.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Image(
                                bitmap = bitmap.asImageBitmap(),
                                contentDescription = activePreview.title,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 160.dp, max = 460.dp)
                                    .clip(RoundedCornerShape(12.dp)),
                                contentScale = ContentScale.Fit,
                            )
                        }
                    } ?: previewText?.let { text ->
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(20.dp))
                                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                                .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(20.dp))
                                .horizontalScroll(rememberScrollState())
                                .padding(14.dp)
                        ) {
                            SelectionContainer {
                                Text(
                                    text = text,
                                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                    color = MaterialTheme.colorScheme.onSurface,
                                    softWrap = false,
                                )
                            }
                        }
                    } ?: if (!loadingPreview) {
                        NolaCard {
                            Text(activePreview.title, style = MaterialTheme.typography.titleSmall)
                            activePreview.mimeType?.takeIf { it.isNotBlank() }?.let { mime ->
                                Text(mime, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            TextButton(
                                onClick = {
                                    openAttachmentPreview(context, activePreview.uri, activePreview.mimeType, activePreview.title)
                                },
                                modifier = Modifier.heightIn(min = 48.dp),
                            ) {
                                Text(stringResource(R.string.intelligence_view))
                            }
                        }
                    } else Unit
                }
            }
        }
        return
    }

    val messages = state.messages.filter { it.conversationId == state.conversationId }
    val parts = messages.flatMap { it.canonicalParts }.filter {
        it is com.nola.domain.projection.ConversationProjectionV1.Part.Source ||
            it is com.nola.domain.projection.ConversationProjectionV1.Part.Citation ||
            it is com.nola.domain.projection.ConversationProjectionV1.Part.Attachment
    }
    val sources = messages.flatMap { com.nola.domain.model.decodeAnswerSourcesFromMeta(it.meta) }.distinctBy { it.id }
    val attachments = messages.flatMap { decodeMessageAttachments(it.meta) }.distinctBy { it.uri }
    val selectedDataSources = state.dataSources.filter { it.id in state.selectedDataSourceIds }
    Column(Modifier.fillMaxSize().testTag("inspector.resources.list")) {
        NolaTopAppBar(title = stringResource(R.string.inspector_resources), onBack = onClose)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (parts.isEmpty() && sources.isEmpty() && attachments.isEmpty() && selectedDataSources.isEmpty()) {
                NolaEmptyState(
                    icon = Icons.Filled.FolderOpen,
                    title = stringResource(R.string.inspector_no_resources),
                )
            }
            if (parts.isNotEmpty() || sources.isNotEmpty()) {
                NolaCard {
                    NolaSectionTitle(icon = Icons.Filled.FolderOpen, title = stringResource(R.string.chat_sources_title))
                    messages.forEach { message -> key(message.conversationId, message.id) {
                        val messageParts = message.canonicalParts.filter {
                            it is com.nola.domain.projection.ConversationProjectionV1.Part.Source ||
                                it is com.nola.domain.projection.ConversationProjectionV1.Part.Citation ||
                                it is com.nola.domain.projection.ConversationProjectionV1.Part.Attachment
                        }
                        if (messageParts.isNotEmpty()) {
                            CanonicalPartReaderBoundary(message.conversationId, message.id, messageParts) { onReadText ->
                                CanonicalSourceCards(messageParts, onReadText)
                            }
                        }
                    } }
                    if (sources.isNotEmpty()) AnswerSourcesList(sources)
                }
            }
            if (attachments.isNotEmpty()) {
                NolaCard {
                    NolaSectionTitle(icon = Icons.Filled.AttachFile, title = stringResource(R.string.inspector_resources))
                    attachments.forEachIndexed { index, attachment ->
                        if (index > 0) HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                        val canOpen = canPreviewAttachmentUri(attachment.uri)
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .clickable(enabled = canOpen, role = Role.Button) {
                                    when (resolveAttachmentPreviewTarget(attachment.uri, hasInlineInspector = true)) {
                                        AttachmentPreviewTarget.InlineInspector -> setPreview(
                                            AndroidInlinePreviewRequest(attachment.uri, attachment.mimeType, attachment.name)
                                        )
                                        AttachmentPreviewTarget.ExternalBrowser -> openAttachmentPreview(
                                            context, attachment.uri, attachment.mimeType, attachment.name
                                        )
                                        AttachmentPreviewTarget.Unsupported -> Unit
                                    }
                                },
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                attachment.name,
                                style = MaterialTheme.typography.bodyMedium,
                                color = if (canOpen) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                                modifier = Modifier.weight(1f),
                            )
                            NolaBadge(text = attachment.sizeLabel, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
            }
            if (selectedDataSources.isNotEmpty()) {
                NolaCard {
                    NolaSectionTitle(icon = Icons.Filled.Storage, title = stringResource(R.string.data_sources_screen_title))
                    selectedDataSources.forEachIndexed { index, source ->
                        if (index > 0) HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                        Text(source.name, style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
        }
    }
}

private fun isPdfPreviewUri(uri: String, mimeType: String?): Boolean {
    if (mimeType?.equals("application/pdf", ignoreCase = true) == true) return true
    return uri.substringBefore('?').endsWith(".pdf", ignoreCase = true)
}

private suspend fun loadPdfPreviewPages(
    context: android.content.Context,
    rawUri: String,
    maxPages: Int = 6,
): List<android.graphics.Bitmap> = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
    val parsed = android.net.Uri.parse(rawUri)
    val pfd = when (parsed.scheme?.lowercase()) {
        "content" -> runCatching { context.contentResolver.openFileDescriptor(parsed, "r") }.getOrNull()
        "file", null -> {
            val file = java.io.File(parsed.path ?: rawUri)
            if (file.isFile) runCatching { android.os.ParcelFileDescriptor.open(file, android.os.ParcelFileDescriptor.MODE_READ_ONLY) }.getOrNull() else null
        }
        else -> null
    } ?: return@withContext emptyList()
    pfd.use { descriptor ->
        runCatching {
            android.graphics.pdf.PdfRenderer(descriptor).use { renderer ->
                val count = renderer.pageCount.coerceAtMost(maxPages)
                buildList {
                    for (i in 0 until count) {
                        renderer.openPage(i).use { page ->
                            val targetW = 800
                            val targetH = ((page.height.toFloat() / page.width.coerceAtLeast(1).toFloat()) * targetW).toInt().coerceIn(200, 1800)
                            val bmp = android.graphics.Bitmap.createBitmap(targetW, targetH, android.graphics.Bitmap.Config.ARGB_8888)
                            bmp.eraseColor(android.graphics.Color.WHITE)
                            page.render(bmp, null, null, android.graphics.pdf.PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                            add(bmp)
                        }
                    }
                }
            }
        }.getOrDefault(emptyList())
    }
}

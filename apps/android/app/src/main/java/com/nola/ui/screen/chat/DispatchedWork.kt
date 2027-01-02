// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.core.DelegatedTask
import com.nola.core.ChangeList
import com.nola.core.CoreAction
import com.nola.core.DispatchedTaskView
import com.nola.core.exactStr
import com.nola.ui.components.*
import com.nola.ui.theme.NolaIcons
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject

/** The run that still works or waits for a decision, for the hint above the composer. */
internal fun openDispatch(tasks: List<DelegatedTask>): DispatchedTaskView.Run? =
    tasks.firstOrNull { it.view?.tone in setOf("active", "waiting", "attention") }?.view?.run

/** Work handed to other agents. Core writes every text and decides which actions fit. */
@Composable
internal fun DispatchedWork(
    tasks: List<DelegatedTask>,
    control: suspend (action: String, id: String, prompt: String?) -> JsonObject,
    onChanged: () -> Unit,
) {
    val runs = remember(tasks) { tasks.groupBy { it.lineage.parentTaskId.orEmpty() } }
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf<String?>(null) }
    var problem by remember { mutableStateOf<Pair<String, String>?>(null) }
    var question by remember { mutableStateOf<Pair<CoreAction, String>?>(null) }
    var continuing by rememberSaveable { mutableStateOf<String?>(null) }
    var changes by remember { mutableStateOf<Pair<String, JsonObject?>?>(null) }
    val failure = stringResource(R.string.dispatch_action_failed)

    fun act(action: CoreAction, id: String, prompt: String? = null) {
        if (busy != null) return
        busy = id
        problem = null
        val reads = action.id == "diff"
        if (reads) changes = tasks.firstOrNull { it.id == id }?.displayTitle.orEmpty() to null
        scope.launch {
            try {
                val answer = control(action.id, id, prompt)
                if (reads) changes = changes?.copy(second = answer) else {
                    if (action.id == "continue") continuing = null
                    onChanged()
                }
            } catch (cancel: CancellationException) { throw cancel }
            catch (error: Exception) {
                if (reads) changes = null
                problem = id to (error.localizedMessage?.takeIf(String::isNotBlank) ?: failure)
            } finally { busy = null }
        }
    }
    fun choose(action: CoreAction, id: String) = when {
        action.confirm != null -> question = action to id
        action.id == "continue" -> continuing = id.takeUnless { it == continuing }
        else -> act(action, id)
    }

    runs.forEach { (runId, items) ->
        key(runId) {
            val run = items.firstNotNullOfOrNull { it.view?.run }
            NolaCard(Modifier.testTag("inspector.dispatch.$runId").animateContentSize()) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(stringResource(R.string.dispatch_title), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        run?.title?.takeIf(String::isNotBlank)?.let {
                            Text(it, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    if (run != null) {
                        NolaBadge(listOfNotNull(run.status, run.count).joinToString(" "), tint = dispatchTone(run.tone))
                        run.actions.forEach { CoreActionButton(it, enabled = busy == null) { choose(it, runId) } }
                    }
                }
                Problem(problem, runId)
                items.forEach { task ->
                    val view = task.view ?: return@forEach
                    key(task.id) {
                        HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                        DispatchedTask(task, view, enabled = busy == null) { choose(it, task.id) }
                        Problem(problem, task.id)
                        val next = view.actions.firstOrNull { it.id == "continue" }
                        AnimatedVisibility(continuing == task.id && next != null, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                            if (next != null) ContinueField(next.label, enabled = busy == null) { act(next, task.id, it) }
                        }
                    }
                }
            }
        }
    }
    question?.let { (action, id) -> CoreActionQuestion(action, { question = null }) { act(action, id) } }
    changes?.let { (title, report) -> ChangesSheet(title, report) { changes = null } }
}

/** One task: what it is, how it goes, and what can be done. Own tasks and the work of other agents read the same. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TaskRow(
    title: String, status: String, tone: String, tag: String, actions: List<CoreAction>, enabled: Boolean,
    choose: (CoreAction) -> Unit, details: @Composable ColumnScope.() -> Unit,
) {
    Row(Modifier.fillMaxWidth().testTag(tag)) {
        Box(Modifier.padding(top = 7.dp).size(7.dp).background(dispatchTone(tone), CircleShape))
        Column(Modifier.weight(1f).padding(start = 11.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium,
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(status, Modifier.padding(top = 2.dp), style = MaterialTheme.typography.labelMedium, color = dispatchTone(tone))
            }
            details()
            if (actions.isNotEmpty()) FlowRow(
                Modifier.padding(top = 5.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                actions.forEach { CoreActionButton(it, primary = it.id == "merge", enabled = enabled) { choose(it) } }
            }
        }
    }
}

@Composable
private fun Note(text: String, color: Color = MaterialTheme.colorScheme.onSurfaceVariant) =
    Text(text, style = MaterialTheme.typography.bodySmall, color = color, maxLines = 4, overflow = TextOverflow.Ellipsis)

@Composable
private fun DispatchedTask(task: DelegatedTask, view: DispatchedTaskView, enabled: Boolean, choose: (CoreAction) -> Unit) =
    TaskRow(task.displayTitle.orEmpty(), view.status, view.tone, "inspector.dispatch.task.${task.id}", view.actions, enabled, choose) {
        Text(buildAnnotatedString {
            append(listOfNotNull(view.agent.takeIf(String::isNotBlank), view.progress, view.files).joinToString(" · "))
            if (view.files != null) {
                if (view.insertions > 0) withStyle(SpanStyle(color = NolaColors.success)) { append("  +${view.insertions}") }
                if (view.deletions > 0) withStyle(SpanStyle(color = MaterialTheme.colorScheme.error)) { append("  −${view.deletions}") }
            }
        }, style = MaterialTheme.typography.labelSmall.tabular, color = MaterialTheme.colorScheme.onSurfaceVariant)
        val notice = view.notice
        if (notice != null) {
            val time = notice.at_ms?.let { " " + DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(it)) }.orEmpty()
            Note(notice.text + time, dispatchTone(notice.tone))
        } else task.currentStep?.takeIf { view.tone != "active" }?.let { Note(it) }
    }

/** Tasks that this conversation's own agent gave away. [open] shows the conversation of one. */
@Composable
internal fun DelegatedTasks(
    tasks: List<DelegatedTask>,
    control: suspend (action: String, id: String, prompt: String?) -> JsonObject,
    open: (DelegatedTask, String) -> Unit,
    onChanged: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf<String?>(null) }
    var problem by remember { mutableStateOf<Pair<String, String>?>(null) }
    val failure = stringResource(R.string.dispatch_action_failed)
    val active = tasks.count { it.isActive }

    fun choose(action: CoreAction, task: DelegatedTask) {
        if (action.id == "open") { action.conversationId?.let { open(task, it) }; return }
        if (busy != null) return
        busy = task.id
        problem = null
        scope.launch {
            try { control(action.id, task.id, null); onChanged() }
            catch (cancel: CancellationException) { throw cancel }
            catch (error: Exception) { problem = task.id to (error.localizedMessage?.takeIf(String::isNotBlank) ?: failure) }
            finally { busy = null }
        }
    }

    NolaCard(Modifier.testTag("inspector.delegation").animateContentSize()) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            NolaSectionTitle(title = stringResource(R.string.inspector_delegation_title), modifier = Modifier.weight(1f))
            NolaBadge(
                if (active > 0) stringResource(R.string.inspector_delegation_running_total, active, tasks.size)
                else stringResource(R.string.inspector_delegation_total, tasks.size),
                tint = if (active > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        tasks.forEach { task ->
            key(task.id) {
                HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                val title = task.taskHeading() ?: stringResource(R.string.chat_task_agent)
                // A computer with an older version sends only the bare state.
                val status = task.statusText ?: progressStatusText(task.state)
                val tone = task.tone ?: if (task.isActive) "active" else "muted"
                TaskRow(title, status, tone, "inspector.delegation.task.${task.id}", task.actions, enabled = busy == null, choose = { choose(it, task) }) {
                    listOfNotNull(task.expertName?.takeIf { it.isNotBlank() && it != title }, formatTaskExecutionTarget(task.executionBackend, task.resolvedModel))
                        .takeIf { it.isNotEmpty() }?.let {
                            Text(it.joinToString(" · "), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    TaskAssignmentInfo(task)
                    if (task.awaitingCoordinatorReply) Note(stringResource(R.string.verify_waiting_for_coordinator), MaterialTheme.colorScheme.onSurface)
                    else task.currentStep?.takeIf { it.isNotBlank() && it != title }?.let { Note(it) }
                    Problem(problem, task.id)
                }
            }
        }
    }
}

@Composable
private fun ContinueField(label: String, enabled: Boolean, send: (String) -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    NolaTextField(
        text, { text = it }, Modifier.fillMaxWidth(), placeholder = { Text(stringResource(R.string.dispatch_continue_hint)) }, maxLines = 5,
        trailingIcon = {
            IconButton(onClick = { send(text.trim()) }, enabled = enabled && text.isNotBlank()) { Icon(NolaIcons.Arrow, label) }
        },
    )
}

@Composable
private fun Problem(problem: Pair<String, String>?, id: String) {
    if (problem?.first == id) Text(problem.second, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChangesSheet(title: String, report: JsonObject?, onDismiss: () -> Unit) {
    NolaModalBottomSheet(onDismissRequest = onDismiss) {
        val opened = remember { OpenedChanges() }
        val files = remember(report) { ChangeList.files(report?.get("files")) }
        val inset = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp)
        LazyColumn(Modifier.fillMaxWidth().navigationBarsPadding(), contentPadding = PaddingValues(vertical = 12.dp)) {
            item { Text(title, inset, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold) }
            if (report == null) { item { LinearProgressIndicator(inset) }; return@LazyColumn }
            // A computer with an older version sends the patch without the list.
            val rest = if (files.isNullOrEmpty()) report.exactStr("diff_patch").orEmpty().ifBlank { report.exactStr("git_status").orEmpty() } else ""
            changedFiles(listOf(ChangeList.Group("work", files = files.orEmpty())), opened)
            if (rest.isNotBlank()) items(diffBlocks(rest), key = { "diff:${it.first}" }) { DiffText(it.second) }
            else if (files.isNullOrEmpty()) item { Text(stringResource(R.string.chat_v2_workspace_review_empty), inset, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            report.exactStr("verify_output")?.takeIf(String::isNotBlank)?.let { checks ->
                item { Spacer(Modifier.height(12.dp)) }
                items(diffBlocks(checks), key = { "check:${it.first}" }) { DiffText(it.second) }
            }
        }
    }
}

@Composable
internal fun dispatchTone(tone: String): Color = when (tone) {
    "active" -> MaterialTheme.colorScheme.primary
    "waiting", "attention" -> NolaColors.warning
    "success" -> NolaColors.success
    "danger" -> MaterialTheme.colorScheme.error
    else -> MaterialTheme.colorScheme.onSurfaceVariant
}

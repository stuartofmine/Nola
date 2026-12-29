// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.core.AgentCoreTaskHandle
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
internal fun openDispatch(tasks: List<AgentCoreTaskHandle>): DispatchedTaskView.Run? =
    tasks.firstOrNull { it.view?.tone in setOf("active", "waiting", "attention") }?.view?.run

/** Work handed to other agents. Core writes every text and decides which actions fit. */
@Composable
internal fun DispatchedWork(
    tasks: List<AgentCoreTaskHandle>,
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
    val failure = stringResource(R.string.goal_operation_failed)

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

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DispatchedTask(task: AgentCoreTaskHandle, view: DispatchedTaskView, enabled: Boolean, choose: (CoreAction) -> Unit) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Row(Modifier.fillMaxWidth().testTag("inspector.dispatch.task.${task.id}")) {
        Box(Modifier.padding(top = 7.dp).size(7.dp).background(dispatchTone(view.tone), CircleShape))
        Column(Modifier.weight(1f).padding(start = 11.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(task.displayTitle.orEmpty(), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium,
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(view.status, Modifier.padding(top = 2.dp), style = MaterialTheme.typography.labelMedium, color = dispatchTone(view.tone))
            }
            Text(buildAnnotatedString {
                append(listOfNotNull(view.agent.takeIf(String::isNotBlank), view.progress, view.files).joinToString(" · "))
                if (view.files != null && view.insertions + view.deletions > 0) {
                    withStyle(SpanStyle(color = NolaColors.success)) { append("  +${view.insertions}") }
                    withStyle(SpanStyle(color = MaterialTheme.colorScheme.error)) { append(" −${view.deletions}") }
                }
            }, style = MaterialTheme.typography.labelSmall.tabular, color = muted)
            val note = view.notice?.let { notice ->
                notice.text + notice.at_ms?.let { " " + DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(it)) }.orEmpty()
            } ?: task.currentStep?.takeIf { view.tone != "active" }
            note?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = view.notice?.let { notice -> dispatchTone(notice.tone) } ?: muted,
                    maxLines = 4, overflow = TextOverflow.Ellipsis)
            }
            if (view.actions.isNotEmpty()) FlowRow(
                Modifier.padding(top = 5.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                view.actions.forEach { CoreActionButton(it, primary = it.id == "merge", enabled = enabled) { choose(it) } }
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
        Column(
            Modifier.fillMaxWidth().navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            if (report == null) LinearProgressIndicator(Modifier.fillMaxWidth()) else {
                val patch = report.exactStr("diff_patch").orEmpty().ifBlank { report.exactStr("git_status").orEmpty() }
                if (patch.isBlank()) Text(stringResource(R.string.chat_v2_workspace_review_empty), color = MaterialTheme.colorScheme.onSurfaceVariant)
                else DiffText(patch)
                report.exactStr("verify_output")?.takeIf(String::isNotBlank)?.let { DiffText(it) }
            }
        }
    }
}

/** A patch by file. Long lines scroll, so that the columns of code stay readable on a phone. */
@Composable
internal fun DiffText(patch: String) {
    val added = NolaColors.success
    val removed = MaterialTheme.colorScheme.error
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val text = remember(patch, added, removed, muted) {
        buildAnnotatedString {
            // Between "diff --git" and the first "@@", lines name the file. After that, they are its content.
            var heading = false
            patch.trimEnd().lineSequence().forEach { line ->
                fun put(style: SpanStyle, content: String = line) {
                    if (length > 0) append('\n')
                    withStyle(style) { append(content) }
                }
                when {
                    line.startsWith("diff --git ") -> {
                        heading = true
                        val path = line.substringAfterLast(" b/")
                        put(SpanStyle(fontWeight = FontWeight.SemiBold), if (length > 0) "\n$path" else path)
                    }
                    heading && (line.startsWith("index ") || line.startsWith("--- ") || line.startsWith("+++ ")) -> Unit
                    line.startsWith("@@") -> { heading = false; put(SpanStyle(color = muted)) }
                    heading -> put(SpanStyle(color = muted))
                    line.startsWith("+") -> put(SpanStyle(color = added))
                    line.startsWith("-") -> put(SpanStyle(color = removed))
                    else -> put(SpanStyle())
                }
            }
        }
    }
    Box(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
        Text(text, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, softWrap = false)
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

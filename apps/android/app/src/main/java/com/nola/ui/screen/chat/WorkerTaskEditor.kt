// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaTextField
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.remote.dto.VerifyDestination
import com.nola.data.remote.dto.VerifyNodes
import com.nola.data.remote.dto.HostConversationProject
import com.nola.data.remote.dto.VerifyRunSummary
import com.nola.data.remote.dto.WorkerTask
import com.nola.data.remote.dto.WorkerTaskIssue
import com.nola.ui.components.rememberWorkerPairingStrings
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.async
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.supervisorScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout

@Stable
internal class WorkerTaskDraft {
    var forModel by mutableStateOf<Boolean?>(null)
    var goal by mutableStateOf("")
    var command by mutableStateOf("")
    var fileText by mutableStateOf("")
    var selection by mutableStateOf<VerifyDestination.Id?>(null)

    fun request(project: HostConversationProject, destination: VerifyDestination): WorkerTask {
        val model = forModel == true
        return WorkerTask(
            project, destination, model, if (model) goal.trim() else command.trim(),
            if (model) fileText.lineSequence().map { it.trim() }.filter { it.isNotEmpty() }.toList() else emptyList(),
        )
    }

    fun accepted(task: WorkerTask) {
        if (task.forModel) {
            goal = ""
            fileText = ""
        } else command = ""
    }
}

@Composable
internal fun WorkerTaskEditor(
    target: ChatViewModel.HostConversationTarget,
    viewModel: ChatViewModel,
    draft: WorkerTaskDraft,
    operation: MutableState<Boolean>,
    onBack: () -> Unit,
    onProject: () -> Unit,
    onFinish: (VerifyRunSummary?) -> Unit,
) {
    val copy = rememberWorkerPairingStrings()
    var busy by operation
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    val list = rememberLazyListState()
    var retryPending by remember(target) { mutableStateOf(false) }
    var revision by remember { mutableIntStateOf(0) }
    var issue by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(true) }
    var nodes by remember { mutableStateOf<VerifyNodes?>(null) }
    var project by remember { mutableStateOf<HostConversationProject?>(null) }
    var confirmation by remember { mutableStateOf<WorkerTask?>(null) }

    LaunchedEffect(target, revision) {
        val retry = retryPending
        retryPending = false
        loading = true
        var error = "unavailable"
        try {
            val (current, folder) = supervisorScope {
                val projectRead = async { withTimeout(12_000) { viewModel.conversationProject(target) } }
                val devices = withTimeout(12_000) { viewModel.verifyNodes(target, retry = retry) }
                error = "projectUnavailable"
                devices to projectRead.await()
            }
            ensureActive()
            nodes = current
            project = folder
            if (draft.forModel == null) draft.forModel = VerifyDestination.options(current, true).isNotEmpty()
        } catch (_: Exception) {
            ensureActive()
            project = null
            issue = error
        } finally {
            loading = false
        }
    }

    val forModel = draft.forModel == true
    val options = remember(nodes, forModel) { nodes?.let { VerifyDestination.options(it, forModel) }.orEmpty() }
    val group = if (draft.selection == null) options.singleOrNull() else options.firstOrNull { it.id == draft.selection }
    // The confirmation displays and submits one immutable, reviewed task.
    val preview = confirmation
    val request = preview ?: project?.let { if (group != null) draft.request(it, group) else null }
    val missing = when {
        preview != null -> preview.inputIssue()
        project?.folder.isNullOrBlank() -> "requireGit"
        nodes?.host?.onlineNodes == 0 -> "noNodes"
        options.isEmpty() -> "noMatch"
        group == null -> "selectTarget"
        else -> request?.inputIssue()
    }

    fun back() {
        if (busy) return
        if (preview == null) onBack()
        else {
            list.requestScrollToItem(0)
            confirmation = null
        }
    }

    fun proceed() {
        if (busy || loading || confirmation != preview || missing != null || request == null) return
        focus.clearFocus()
        issue = null
        list.requestScrollToItem(0)
        if (preview == null) {
            confirmation = request
            return
        }
        busy = true
        scope.launch {
            try {
                val receipt = viewModel.dispatchWorkerTask(target, preview)
                ensureActive()
                onFinish(receipt)
                confirmation = null
                draft.accepted(preview)
            } catch (failure: WorkerTaskIssue) {
                ensureActive()
                confirmation = null
                issue = failure.key
                revision++
            } catch (_: Exception) {
                ensureActive()
                // The Host may have accepted this request. Inspect history before retrying.
                onFinish(null)
                confirmation = null
            } finally {
                busy = false
            }
        }
    }

    BackHandler { back() }
    Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                copy(if (preview == null) "newTask" else "checkDispatch"),
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold,
            )
            if (preview == null) IconButton(
                onClick = { retryPending = true; issue = null; revision++ },
                enabled = !busy && !loading, modifier = Modifier.testTag("worker.task.refresh"),
            ) { Icon(NolaIcons.Refresh, contentDescription = copy("refresh")) }
            TextButton(onClick = ::back, enabled = !busy, modifier = Modifier.testTag("worker.task.back")) {
                Text(copy(if (preview == null) "workerCancel" else "backToEdit"))
            }
        }
        LazyColumn(
            state = list,
            modifier = Modifier.weight(1f).fillMaxWidth().testTag("worker.task.content"),
            contentPadding = PaddingValues(horizontal = 18.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            if (preview != null) {
                item("summary") {
                    TaskHeading(copy("destination"))
                    TaskDestination(preview.group, true)
                    TaskGuidance(copy("snapshotNotice"))
                }
                item("project") { ProjectFolder(preview.project, null) }
                item("details") {
                    TaskHeading(copy(if (preview.forModel) "modelCheck" else "taskCommand"))
                    SelectionContainer {
                        Text(
                            preview.prompt, modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp),
                            fontFamily = if (preview.forModel) FontFamily.Default else FontFamily.Monospace,
                        )
                    }
                    if (preview.forModel) {
                        TaskHeading(copy("files"))
                        SelectionContainer {
                            Text(
                                preview.files.joinToString("\n"), modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp),
                                fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium,
                            )
                        }
                    }
                    TaskGuidance(copy(if (preview.forModel) "modelNotice" else "commandNotice"))
                }
            } else if (nodes == null && loading) {
                item("loading") {
                    Row(
                        Modifier.fillMaxWidth().padding(vertical = 14.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
                    ) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        Text(stringResource(R.string.verify_preparing_task), style = MaterialTheme.typography.bodyMedium)
                    }
                }
            } else {
                item("mode") {
                    TaskHeading(copy("taskDetails"))
                    WorkerChoiceGroup(
                        listOf("modelCheck", "commandCheck"), if (forModel) "modelCheck" else "commandCheck",
                        enabled = !loading, label = { copy(it) }, tagPrefix = "worker.task.kind",
                    ) { kind ->
                        focus.clearFocus()
                        draft.forModel = kind == "modelCheck"
                        draft.selection = null
                        if (project != null) issue = null
                    }
                }
                if (forModel) {
                    item("goal") {
                        NolaTextField(
                            draft.goal, { draft.goal = it }, label = { Text(copy("goal")) },
                            minLines = 2, maxLines = 5, modifier = Modifier.fillMaxWidth().testTag("worker.task.goal"),
                        )
                    }
                    item("files") {
                        TaskInput(draft.fileText, { draft.fileText = it }, copy("files"), "worker.task.files")
                        TaskGuidance(copy("paths"))
                    }
                } else {
                    item("command") {
                        TaskInput(draft.command, { draft.command = it }, copy("taskCommand"), "worker.task.command")
                    }
                }
                item("notice") {
                    TaskGuidance(copy(if (forModel) "modelNotice" else "commandNotice"))
                }
                if (options.isNotEmpty()) {
                    item("destination") { TaskHeading(copy("destination")) }
                    items(options, key = { "dest-" + it.id.os + "/" + it.id.capability }) { choice ->
                        TaskDestination(choice, choice == group) { draft.selection = choice.id }
                    }
                }
                project?.let { current ->
                    item("project") { ProjectFolder(current, onProject) }
                }
            }
        }
        Column(Modifier.fillMaxWidth().padding(start = 18.dp, end = 18.dp, bottom = 12.dp)) {
            if (issue != null || (!loading && missing != null)) Text(
                if (issue == null && missing == "requireGit" && project != null) {
                    stringResource(R.string.verify_select_host_project)
                } else copy(issue ?: missing.orEmpty()),
                color = if (issue != null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodyMedium, modifier = Modifier.fillMaxWidth().padding(vertical = 6.dp),
            )
            Button(
                onClick = ::proceed,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    .testTag(if (preview == null) "worker.task.review" else "worker.task.send"),
                enabled = !loading && !busy && request != null && missing == null,
            ) {
                if (busy || (loading && nodes != null)) {
                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                    Spacer(Modifier.width(8.dp))
                }
                Text(copy(if (busy) "startingRun" else if (preview == null) "checkDispatch" else "sendTask"))
            }
        }
    }
}

@Composable
private fun TaskGuidance(text: String) {
    Text(text, color = MaterialTheme.colorScheme.onSurface, style = MaterialTheme.typography.bodyMedium)
}

@Composable
private fun TaskHeading(text: String) {
    Text(text, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
}

@Composable
private fun TaskInput(value: String, onChange: (String) -> Unit, label: String, tag: String) {
    NolaTextField(
        value, onChange, label = { Text(label) },
        modifier = Modifier.fillMaxWidth().testTag(tag),
        minLines = 2, maxLines = 6,
        textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
    )
}

@Composable
private fun ProjectFolder(project: HostConversationProject, onChange: (() -> Unit)?) {
    val copy = rememberWorkerPairingStrings()
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        TaskHeading(copy("projectOnHost"))
        project.folder?.takeIf { it.isNotBlank() }?.let { path ->
            SelectionContainer { Text(path, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium) }
        }
        if (onChange != null) OutlinedButton(onClick = onChange, modifier = Modifier.testTag("worker.task.project")) {
            Text(copy("chooseProject"))
        }
    }
}

@Composable
private fun TaskDestination(group: VerifyDestination, selected: Boolean, onSelect: (() -> Unit)? = null) {
    val copy = rememberWorkerPairingStrings()
    val cap = group.id.capability
    val label = if (cap in listOf("default", "gui", "headless")) copy(cap + "Cap") else cap
    Surface(
        color = if (selected) com.nola.ui.components.NolaColors.info.copy(alpha = 0.08f) else MaterialTheme.colorScheme.surfaceContainerHigh,
        border = androidx.compose.foundation.BorderStroke(1.dp, if (selected) com.nola.ui.components.NolaColors.info.copy(alpha = 0.4f)
            else com.nola.ui.components.NolaColors.hairlineBorder),
        contentColor = MaterialTheme.colorScheme.onSurface,
        modifier = Modifier.fillMaxWidth().padding(vertical = if (onSelect == null) 8.dp else 0.dp),
        shape = RoundedCornerShape(NolaRadius.panel),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth()
                .then(if (onSelect == null) Modifier else Modifier.selectable(selected, role = Role.RadioButton, onClick = onSelect))
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                TaskHeading(verifyOsName(group.id.os) + " · " + label)
                group.members.forEach { member ->
                    val source = member.source?.takeIf { it in listOf("host", "worker", "delegated") }
                    Text(listOfNotNull(member.name, source?.let { copy(it + "Model") }).joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall)
                }
            }
            if (onSelect != null) RadioButton(selected, onClick = null)
        }
    }
}

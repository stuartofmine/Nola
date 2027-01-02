// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.scheduled

import android.Manifest
import android.content.Context
import android.os.Build
import android.text.format.DateFormat
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationManagerCompat
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.local.OnCoreChange
import com.nola.data.repository.ScheduledTask
import com.nola.data.repository.TaskRun
import com.nola.ui.components.*
import com.nola.ui.screen.activity.ActivityScreen
import com.nola.ui.screen.settings.openNotificationSettings
import com.nola.ui.theme.NolaIcons
import java.text.SimpleDateFormat
import java.util.Date

/** What Nola does on time on this phone: the tasks, how the last run of each went, and their editor. */
@Composable
fun ScheduledTasksScreen(
    onBack: (() -> Unit)? = null, onCreateInChat: () -> Unit = {}, onOpenConversation: (String) -> Unit = {},
    viewModel: ScheduledTasksViewModel = hiltViewModel(),
) {
    val context = LocalContext.current
    val state by viewModel.state.collectAsStateWithLifecycle()
    var history by rememberSaveable { mutableStateOf<String?>(null) }
    var editing by rememberSaveable { mutableStateOf<String?>(null) }
    var renews by rememberSaveable { mutableStateOf(false) }
    var deleting by rememberSaveable { mutableStateOf<String?>(null) }
    var search by rememberSaveable { mutableStateOf("") }
    OnCoreChange("automations", "activity") { viewModel.load() }

    // A task that nobody hears of is asked about once, when it is switched on.
    var unheard by rememberSaveable { mutableStateOf(false) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted -> unheard = !granted }
    LifecycleResumeEffect(Unit) {
        if (heard(context)) unheard = false
        onPauseOrDispose { }
    }
    val askToNotify = {
        if (!heard(context)) {
            if (!unheard && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) permission.launch(Manifest.permission.POST_NOTIFICATIONS) else unheard = true
        }
    }
    val tasks = state.tasks

    tasks?.find { it.id == history }?.let { task ->
        BackHandler { history = null }
        ActivityScreen(onOpenConversation = onOpenConversation, viewModel = hiltViewModel(key = "task:${task.id}"), task = task.id, taskName = task.name, onBack = { history = null })
        return
    }
    tasks?.find { it.id == deleting }?.let { task ->
        NolaConfirmDialog(stringResource(R.string.scheduled_delete_confirm_title), stringResource(R.string.scheduled_delete_confirm_message),
            stringResource(R.string.common_delete), onDismiss = { deleting = null }, onConfirm = { viewModel.delete(task.id); deleting = null })
    }
    editing?.let { id ->
        // As it was when the editor opened. Core refuses to write over what somebody else changed since.
        val task = remember(id, tasks != null) { tasks?.find { it.id == id } }
        if (id == ScheduledTasksViewModel.NEW || task != null) ScheduledTaskEditor(task, viewModel::sourceChoices, saving = id in state.busy, failure = state.saveFailure, renews = renews, onDismiss = { editing = null }) { draft ->
            viewModel.save(task, draft.name, draft.prompt, draft.schedule, draft.source, draft.url) { editing = null; askToNotify() }
        }
    }
    val edit = { id: String -> viewModel.beginEditing(); renews = false; editing = id }
    val create = { edit(ScheduledTasksViewModel.NEW) }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background, contentWindowInsets = WindowInsets(0),
        topBar = {
            NolaTopAppBar(stringResource(R.string.scheduled_title), onBack = onBack) {
                // An empty page has the labelled buttons instead.
                if (!tasks.isNullOrEmpty()) {
                    val label = stringResource(R.string.scheduled_create_in_chat)
                    if (LocalConfiguration.current.screenWidthDp < 600) {
                        NolaIconButton(label, onCreateInChat) { Icon(painterResource(R.drawable.nola_chat), label, Modifier.size(20.dp)) }
                    } else TextButton(onCreateInChat) { Icon(NolaIcons.Sparkle, null); Spacer(Modifier.width(6.dp)); Text(label) }
                    IconButton(create, Modifier.testTag("scheduled.create")) {
                        Icon(NolaIcons.Plus, stringResource(R.string.scheduled_action_editor_new), Modifier.size(20.dp))
                    }
                }
            }
        },
    ) { padding ->
        Box(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.TopCenter) {
            LazyColumn(
                Modifier.widthIn(max = 840.dp).fillMaxSize().imePadding().padding(horizontal = nolaPageGutter()),
                contentPadding = PaddingValues(bottom = NolaSpacing.xxl), verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
            ) {
                if (unheard && !tasks.isNullOrEmpty()) item {
                    Problem(stringResource(R.string.settings_notification_permissions_blocked), stringResource(R.string.permission_settings_open),
                        Modifier.testTag("scheduled.notification-settings"), wrong = false) { openNotificationSettings(context) }
                }
                state.failure?.let { item { Problem(it, stringResource(R.string.common_refresh), onClick = viewModel::load) } }
                if (tasks == null) {
                    if (state.failure == null) item { Box(Modifier.fillMaxWidth().padding(NolaSpacing.xxl), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp), color = MaterialTheme.colorScheme.onSurface) } }
                } else if (tasks.isEmpty()) item {
                    NolaEmptyState(NolaIcons.Clock, stringResource(R.string.scheduled_no_automations), stringResource(R.string.scheduled_no_automations_message)) {
                        NolaActionButton(create, Modifier.heightIn(min = 44.dp).testTag("scheduled.create")) { Text(stringResource(R.string.scheduled_action_editor_new)) }
                        TextButton(onCreateInChat) { Text(stringResource(R.string.scheduled_create_in_chat)) }
                    }
                } else {
                    // A handful of tasks needs no search.
                    if (tasks.size > 5) item { NolaListSearch(search, stringResource(R.string.scheduled_filter_search), { search = it }, onSearch = {}, onClear = { search = "" }) }
                    val words = search.trim().takeIf { tasks.size > 5 }.orEmpty()
                    val shown = tasks.filter { it.name.contains(words, true) || it.prompt.contains(words, true) }
                    if (shown.isEmpty()) item {
                        NolaEmptyState(NolaIcons.Search, stringResource(R.string.scheduled_filter_empty_title)) {
                            TextButton({ search = "" }) { Text(stringResource(R.string.scheduled_filter_reset)) }
                        }
                    }
                    items(shown, key = { it.id }) { task ->
                        ScheduledTaskCard(
                            task, busy = task.id in state.busy, onEdit = { edit(task.id) }, onDelete = { deleting = task.id }, onRun = { viewModel.runNow(task.id) },
                            onSwitch = { on -> if (on && task.isOver) { edit(task.id); renews = true } else viewModel.setEnabled(task.id, on) { if (on) askToNotify() } }, onHistory = { history = task.id },
                        )
                    }
                }
            }
        }
    }
}

private fun heard(context: Context) = NotificationManagerCompat.from(context).areNotificationsEnabled()

@Composable
private fun Problem(text: String, action: String, modifier: Modifier = Modifier, wrong: Boolean = true, onClick: () -> Unit) = NolaGroup {
    Row(Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
        Text(text, Modifier.weight(1f).padding(vertical = NolaSpacing.md), style = MaterialTheme.typography.bodySmall,
            color = if (wrong) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
        TextButton(onClick, modifier) { Text(action) }
    }
}

@Composable
private fun ScheduledTaskCard(
    task: ScheduledTask, busy: Boolean, onEdit: () -> Unit, onDelete: () -> Unit, onRun: () -> Unit, onSwitch: (Boolean) -> Unit, onHistory: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    NolaGroup(modifier = Modifier.testTag("scheduled.card.${task.id}")) {
        Row {
            Column(
                Modifier.weight(1f).testTag("scheduled.edit.${task.id}")
                    .clickable(enabled = !busy, onClickLabel = stringResource(R.string.scheduled_edit), role = Role.Button, onClick = onEdit)
                    .padding(start = NolaSpacing.lg, top = 14.dp, bottom = 14.dp, end = NolaSpacing.sm),
                verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs),
            ) {
                Text(task.name, style = MaterialTheme.typography.titleSmall, maxLines = 2, overflow = TextOverflow.Ellipsis,
                    color = if (task.enabled) MaterialTheme.colorScheme.onSurface else quiet)
                Text(whenItRuns(task), style = MaterialTheme.typography.bodySmall, color = quiet)
                if (task.prompt.isNotBlank()) Text(task.prompt, style = MaterialTheme.typography.bodySmall, color = quiet, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Box(Modifier.padding(top = NolaSpacing.xs).size(width = 52.dp, height = 48.dp), contentAlignment = Alignment.Center) {
                if (busy) CircularProgressIndicator(Modifier.size(20.dp), color = MaterialTheme.colorScheme.onSurface, strokeWidth = 2.dp)
                else NolaSwitch(task.enabled, onSwitch, Modifier.testTag("scheduled.toggle.${task.id}"))
            }
            Box(Modifier.padding(top = NolaSpacing.xs)) {
                IconButton({ menu = true }, Modifier.testTag("scheduled.more.${task.id}"), enabled = !busy, colors = IconButtonDefaults.iconButtonColors(contentColor = quiet)) {
                    Icon(NolaIcons.More, stringResource(R.string.scheduled_more_options))
                }
                NolaMenu(menu, { menu = false }) {
                    DropdownMenuItem({ Text(stringResource(R.string.scheduled_run_now)) }, { menu = false; onRun() }, Modifier.testTag("scheduled.run_now.${task.id}"),
                        leadingIcon = { Icon(NolaIcons.Play, null, Modifier.size(18.dp)) }, enabled = task.lastRun?.running != true)
                    DropdownMenuItem({ Text(stringResource(R.string.scheduled_edit)) }, { menu = false; onEdit() }, leadingIcon = { Icon(NolaIcons.Edit, null, Modifier.size(18.dp)) })
                    DropdownMenuItem({ Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) }, { menu = false; onDelete() },
                        leadingIcon = { Icon(NolaIcons.Trash, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.error) })
                }
            }
        }
        task.lastRun?.let { run ->
            NolaGroupDivider()
            LastRun(run, Modifier.testTag("scheduled.history.${task.id}").clickable(role = Role.Button, onClick = onHistory))
        }
    }
}

@Composable
private fun whenItRuns(task: ScheduledTask): String {
    // A task for one time says when, also after that.
    val next = (if (task.schedule.frequency == "once") task.schedule.runAtMs else task.nextAtMs.takeIf { task.enabled }) ?: return task.scheduleText
    val locale = LocalConfiguration.current.locales[0]
    val pattern = DateFormat.getBestDateTimePattern(locale, if (DateFormat.is24HourFormat(LocalContext.current)) "MMMdHm" else "MMMdhm")
    return "${task.scheduleText} · ${SimpleDateFormat(pattern, locale).format(Date(next))}"
}

@Composable
private fun LastRun(run: TaskRun, modifier: Modifier) = Row(
    modifier.fillMaxWidth().heightIn(min = 44.dp).padding(horizontal = NolaSpacing.lg, vertical = 10.dp),
    horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically,
) {
    Box(Modifier.size(7.dp).background(when {
        run.wentWrong -> MaterialTheme.colorScheme.error
        run.running -> NolaColors.info
        else -> NolaColors.success
    }, CircleShape))
    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(listOfNotNull(run.statusText, run.atMs?.takeUnless { run.running }?.let { nolaRelativeTime(it) }).joinToString(" · "),
            style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
        if (!run.previewText.isNullOrBlank()) Text(run.previewText, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
    NolaPageChevron()
}

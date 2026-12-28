package com.nola.ui.screen.scheduled

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.*
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.local.db.entity.ExecutionResultEntity
import com.nola.data.local.db.entity.ScheduledActionEntity
import com.nola.data.repository.AutomationSourceChoice
import com.nola.data.repository.usesRegisteredSource
import com.nola.ui.components.*
import com.nola.ui.screen.home.DataSourcesScreen
import com.nola.ui.screen.settings.openNotificationSettings
import com.nola.work.*
import java.net.URI
import java.text.DateFormat
import java.text.DateFormatSymbols
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun ScheduledActionsScreen(
    onBack: (() -> Unit)? = null,
    onCreateInChat: () -> Unit = {},
    onOpenConversation: ((String) -> Unit)? = null,
    viewModel: ScheduledActionsViewModel = hiltViewModel(),
) {
    val context = LocalContext.current
    var notificationPermissionDenied by rememberSaveable { mutableStateOf(false) }
    val notificationPermissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        notificationPermissionDenied = !granted
    }
    var scheduleNow by remember { mutableStateOf(System.currentTimeMillis()) }
    LifecycleResumeEffect(Unit) {
        scheduleNow = System.currentTimeMillis()
        if (NotificationManagerCompat.from(context).areNotificationsEnabled()) notificationPermissionDenied = false
        onPauseOrDispose { }
    }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    fun ensureNotificationPermissionIfNeeded(enabled: Boolean) {
        if (!enabled || !lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED) ||
            NotificationManagerCompat.from(context).areNotificationsEnabled()) return
        if (!notificationPermissionDenied && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        else notificationPermissionDenied = true
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    var pendingDeleteId by rememberSaveable { mutableStateOf<String?>(null) }
    var editingActionId by rememberSaveable { mutableStateOf<String?>(null) }
    var creatingAction by rememberSaveable { mutableStateOf(false) }
    val beginCreation = {
        viewModel.beginEditing()
        editingActionId = null
        creatingAction = true
    }
    var selectedResultId by rememberSaveable { mutableStateOf<String?>(null) }
    val pendingDelete = pendingDeleteId?.let { id -> state.actions.firstOrNull { it.id == id } }
    val editingAction = editingActionId?.let { id -> state.actions.firstOrNull { it.id == id } }
    val selectedResult = selectedResultId?.let { id ->
        state.latestResultsByAction.values.firstOrNull { it.id == id } ?: state.recentResults.firstOrNull { it.id == id }
    }
    var searchText by rememberSaveable { mutableStateOf("") }
    var selectedFilter by rememberSaveable { mutableStateOf(ScheduledActionFilter.ALL) }
    var showsRecentActivity by rememberSaveable { mutableStateOf(false) }
    val timestamps = remember(state.actions, scheduleNow) { state.actions.associate { it.id to nextScheduledAt(it, scheduleNow) } }
    val orderedActions = remember(state.actions, timestamps) {
        state.actions.sortedWith(compareBy<ScheduledActionEntity> { !it.enabled }.thenBy { timestamps[it.id] ?: Long.MAX_VALUE }.thenBy { it.name.lowercase() })
    }
    val nextAction = orderedActions.firstOrNull { it.enabled && timestamps[it.id] != null }
    val nextTime = nextAction?.let { timestamps[it.id] }
    LaunchedEffect(nextTime, scheduleNow) {
        if (nextTime != null) { delay((nextTime - System.currentTimeMillis()).coerceIn(1L, 60_000L)); scheduleNow = System.currentTimeMillis() }
    }
    val latestResultsByAction = state.latestResultsByAction
    val attentionActionIds = latestResultsByAction.values.filter { scheduledResultNeedsAttention(it.status) }.mapTo(mutableSetOf()) { it.actionId }
    val normalizedQuery = searchText.trim()
    val visibleActions = orderedActions.filter { action ->
        (normalizedQuery.isEmpty() || action.name.contains(normalizedQuery, true) || action.url.contains(normalizedQuery, true) || action.userPrompt.orEmpty().contains(normalizedQuery, true)) &&
            when (selectedFilter) {
                ScheduledActionFilter.ALL -> true
                ScheduledActionFilter.ENABLED -> action.enabled
                ScheduledActionFilter.PAUSED -> !action.enabled
                ScheduledActionFilter.ATTENTION -> action.id in attentionActionIds
            }
    }

    pendingDelete?.let { action ->
        NolaConfirmDialog(
            stringResource(R.string.scheduled_delete_confirm_title), stringResource(R.string.scheduled_delete_confirm_message, action.name),
            stringResource(R.string.common_delete), onDismiss = { pendingDeleteId = null },
            onConfirm = { viewModel.delete(action.id); pendingDeleteId = null },
        )
    }
    selectedResult?.let { result ->
        ExecutionResultDetailSheet(
            latestResultsByAction[result.actionId]?.takeIf { it.id == result.id } ?: state.recentResults.find { it.id == result.id } ?: result,
            onOpenConversation = onOpenConversation, onDismiss = { selectedResultId = null },
        )
    }
    if (creatingAction || editingAction != null) {
        ScheduledActionEditorSheet(
            existing = editingAction,
            loadSources = viewModel::sourceChoices,
            onSave = {
                val enabled = it.enabled
                viewModel.save(it) { creatingAction = false; editingActionId = null; ensureNotificationPermissionIfNeeded(enabled) }
            },
            onDismiss = { creatingAction = false; editingActionId = null },
            isSaving = state.savingActionId != null, saveErrorMessage = state.saveErrorMessage,
            savePersistedBeforeFailure = state.savePersistedBeforeFailure,
        )
    }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background, contentWindowInsets = WindowInsets(0),
        topBar = {
            NolaTopAppBar(stringResource(R.string.scheduled_title), onBack = onBack) {
                if (state.actions.isNotEmpty()) {
                    IconButton(modifier = Modifier.testTag("scheduled.create"), onClick = beginCreation) {
                        Icon(Icons.Filled.Add, stringResource(R.string.scheduled_action_editor_new))
                    }
                    val label = stringResource(R.string.scheduled_create_in_chat)
                    if (LocalConfiguration.current.screenWidthDp < 600) {
                        NolaIconButton(label, onCreateInChat) { Icon(painterResource(R.drawable.nola_chat), label) }
                    } else {
                        TextButton(onCreateInChat) { Icon(Icons.Filled.AutoAwesome, null); Spacer(Modifier.width(6.dp)); Text(label) }
                    }
                }
            }
        },
    ) { padding ->
        Box(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.TopCenter) {
            LazyColumn(
                modifier = Modifier.widthIn(max = 840.dp).fillMaxSize().imePadding().padding(horizontal = NolaSpacing.lg),
                verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
            ) {
                if (notificationPermissionDenied && state.actions.isNotEmpty()) item {
                    NolaCard {
                        Column(Modifier.padding(horizontal = 14.dp, vertical = 8.dp)) {
                            Text(stringResource(R.string.settings_notification_permissions), style = MaterialTheme.typography.titleSmall)
                            Text(stringResource(R.string.settings_notification_permissions_blocked), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            TextButton({ openNotificationSettings(context) }, Modifier.testTag("scheduled.notification-settings")) { Text(stringResource(R.string.permission_settings_open)) }
                        }
                    }
                }
                if (state.actions.isNotEmpty()) item {
                    Spacer(Modifier.height(NolaSpacing.sm))
                    NolaCard {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            Box(Modifier.size(42.dp).clip(CircleShape).background(NolaColors.warning.copy(alpha = 0.12f)), contentAlignment = Alignment.Center) {
                                Icon(Icons.Filled.Schedule, null, tint = NolaColors.warning)
                            }
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(stringResource(R.string.scheduled_next_title), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                Text(nextAction?.name ?: stringResource(R.string.scheduled_next_none), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                                if (nextAction != null && nextTime != null) {
                                    val activeLocale = androidx.compose.ui.platform.LocalConfiguration.current.locales[0] ?: Locale.getDefault()
                                    Text(DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT, activeLocale).format(Date(nextTime)),
                                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
                                }
                            }
                            NolaBadge(stringResource(R.string.scheduled_enabled_total_count, state.actions.count { it.enabled }, state.actions.size), tint = MaterialTheme.colorScheme.primary)
                        }
                    }
                }
                state.errorMessage?.let { error ->
                    item {
                        NolaCard {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                Icon(Icons.Filled.Warning, null, tint = MaterialTheme.colorScheme.error)
                                Column(Modifier.weight(1f)) {
                                    Text(stringResource(R.string.scheduled_load_failed), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.error)
                                    if (error.isNotBlank()) Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                }
                                TextButton(viewModel::loadActions) { Text(stringResource(R.string.common_refresh)) }
                            }
                        }
                    }
                }
                if (state.actions.isNotEmpty()) {
                    item {
                        ScheduledActionsFilterBar(searchText, { searchText = it }, selectedFilter, { selectedFilter = it },
                            state.actions.size, state.actions.count { it.enabled }, attentionActionIds.size)
                    }
                }
                when {
                    state.isLoading && state.actions.isEmpty() -> item {
                        NolaCard {
                            Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                                Text(stringResource(R.string.scheduled_loading), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                    !state.isLoading && state.errorMessage == null && state.actions.isEmpty() -> item {
                        NolaEmptyState(
                            icon = Icons.Filled.Schedule,
                            title = stringResource(R.string.scheduled_no_automations),
                            message = stringResource(R.string.scheduled_no_automations_message),
                        ) {
                            NolaActionButton(beginCreation, Modifier.heightIn(min = 44.dp).testTag("scheduled.create")) {
                                Text(stringResource(R.string.scheduled_action_editor_new))
                            }
                            TextButton(onCreateInChat) { Text(stringResource(R.string.scheduled_create_in_chat)) }
                        }
                    }
                    state.actions.isEmpty() -> Unit
                    visibleActions.isEmpty() -> item {
                        NolaCard {
                            NolaEmptyState(Icons.Filled.Search, stringResource(R.string.scheduled_filter_empty_title), stringResource(R.string.scheduled_filter_empty_message))
                            TextButton({ searchText = ""; selectedFilter = ScheduledActionFilter.ALL }, Modifier.fillMaxWidth()) { Text(stringResource(R.string.scheduled_filter_reset)) }
                        }
                    }
                    else -> items(visibleActions, key = { it.id }, contentType = { "scheduled_action_card" }) { action ->
                        val latestResult = latestResultsByAction[action.id]
                        ScheduledActionCard(
                            action = action, nextTime = timestamps[action.id], latestResult = latestResult, isBusy = action.id in state.busyActionIds,
                            onToggle = { enabled -> viewModel.toggle(action.id, enabled) { ensureNotificationPermissionIfNeeded(enabled) } },
                            onRunNow = { viewModel.runNow(action.id) },
                            onRequestEdit = { viewModel.beginEditing(); creatingAction = false; editingActionId = action.id },
                            onRequestDelete = { pendingDeleteId = action.id },
                            onResultClick = { latestResult?.let { selectedResultId = it.id } },
                        )
                    }
                }
                if (state.recentResults.isNotEmpty()) {
                    item {
                        Surface(
                            onClick = { showsRecentActivity = !showsRecentActivity },
                            modifier = Modifier.fillMaxWidth().testTag("scheduled.recent.toggle"),
                            shape = RoundedCornerShape(20.dp), border = BorderStroke(1.dp, NolaColors.glassBorder),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.34f),
                        ) {
                            Row(Modifier.padding(horizontal = 16.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                                Column(Modifier.weight(1f)) {
                                    Text(stringResource(R.string.scheduled_recent_activity), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                                    Text(stringResource(R.string.scheduled_recent_activity_count, state.recentResults.size), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                Icon(if (showsRecentActivity) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore, stringResource(R.string.scheduled_recent_activity))
                            }
                        }
                    }
                    if (showsRecentActivity) item {
                        NolaCard {
                            state.recentResults.take(10).forEachIndexed { index, result ->
                                if (index > 0) NolaDivider()
                                ExecutionResultRow(result) { selectedResultId = result.id }
                            }
                        }
                    }
                }
                item { Spacer(Modifier.height(NolaSpacing.xxl)) }
            }
        }
    }
}

private enum class ScheduledActionFilter { ALL, ENABLED, PAUSED, ATTENTION }

@Composable
private fun ScheduledActionsFilterBar(
    searchText: String, onSearchTextChange: (String) -> Unit, selectedFilter: ScheduledActionFilter,
    onFilterChange: (ScheduledActionFilter) -> Unit, totalCount: Int, enabledCount: Int, attentionCount: Int,
) {
    val keyboard = LocalSoftwareKeyboardController.current
    val focusManager = LocalFocusManager.current
    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
        OutlinedTextField(
            value = searchText, onValueChange = onSearchTextChange, modifier = Modifier.fillMaxWidth(), singleLine = true, shape = RoundedCornerShape(999.dp),
            leadingIcon = { Icon(Icons.Filled.Search, null) },
            trailingIcon = { if (searchText.isNotEmpty()) IconButton({ onSearchTextChange("") }) { Icon(Icons.Filled.Close, stringResource(R.string.scheduled_filter_clear_search)) } },
            placeholder = { Text(stringResource(R.string.scheduled_filter_search)) },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { focusManager.clearFocus(); keyboard?.hide() }),
        )
        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
            ScheduledActionFilter.entries.forEach { filter ->
                val count = when (filter) {
                    ScheduledActionFilter.ALL -> totalCount; ScheduledActionFilter.ENABLED -> enabledCount
                    ScheduledActionFilter.PAUSED -> totalCount - enabledCount; ScheduledActionFilter.ATTENTION -> attentionCount
                }
                val label = when (filter) {
                    ScheduledActionFilter.ALL -> R.string.scheduled_filter_all; ScheduledActionFilter.ENABLED -> R.string.scheduled_filter_enabled
                    ScheduledActionFilter.PAUSED -> R.string.scheduled_filter_paused; ScheduledActionFilter.ATTENTION -> R.string.scheduled_filter_attention
                }
                NolaChoiceFilterChip(selectedFilter == filter, { onFilterChange(filter) }, { Text("${stringResource(label)} ($count)") })
            }
        }
    }
}

@Composable
fun ScheduledActionCard(
    action: ScheduledActionEntity, nextTime: Long?, latestResult: ExecutionResultEntity?, isBusy: Boolean = false,
    onToggle: (Boolean) -> Unit, onRunNow: () -> Unit = {}, onRequestEdit: () -> Unit, onRequestDelete: () -> Unit, onResultClick: () -> Unit = {},
) {
    var showMenu by remember(action.id) { mutableStateOf(false) }
    val needsAttention = latestResult?.let { scheduledResultNeedsAttention(it.status) } == true
    val isRunning = latestResult?.let { it.status.lowercase(Locale.ROOT) in setOf("pending", "running") && (System.currentTimeMillis() - it.createdAt) < 5 * 60_000L } == true
    Box(Modifier.testTag("scheduled.card.${action.id}")) {
        NolaCard {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    val iconTint = if (action.enabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
                    Box(Modifier.size(38.dp).clip(MaterialTheme.shapes.medium).background(iconTint.copy(alpha = 0.1f)), contentAlignment = Alignment.Center) {
                        Icon(if (action.enabled) Icons.Filled.Schedule else Icons.Filled.Pause, null, Modifier.size(18.dp), tint = iconTint)
                    }
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(action.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        Text(scheduleDescription(action), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    Box {
                        IconButton({ showMenu = true }, enabled = !isBusy && !isRunning, colors = IconButtonDefaults.iconButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant)) {
                            Icon(Icons.Filled.MoreHoriz, stringResource(R.string.scheduled_more_options))
                        }
                        DropdownMenu(showMenu, { showMenu = false }) {
                            DropdownMenuItem({ Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) }, { showMenu = false; onRequestDelete() },
                                leadingIcon = { Icon(Icons.Filled.Delete, null, tint = MaterialTheme.colorScheme.error) })
                        }
                    }
                }
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    when {
                        isRunning || needsAttention -> NolaBadge(resultStatusLabel(latestResult.status), tint = resultStatusColor(latestResult.status))
                        !action.enabled -> NolaBadge(stringResource(R.string.scheduled_paused), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                        else -> NolaBadge(stringResource(R.string.scheduled_filter_enabled), tint = MaterialTheme.colorScheme.primary)
                    }
                    Spacer(Modifier.weight(1f))
                    Box(Modifier.size(width = 52.dp, height = 48.dp), contentAlignment = Alignment.Center) {
                        if (isBusy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                        else NolaSwitch(action.enabled, onToggle, Modifier.testTag("scheduled.toggle.${action.id}"))
                    }
                }
                if (isRunning) {
                    Surface(shape = RoundedCornerShape(20.dp), border = BorderStroke(1.dp, NolaColors.glassBorder), color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.42f)) {
                        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            CircularProgressIndicator(Modifier.size(17.dp), strokeWidth = 2.dp)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(stringResource(R.string.scheduled_result_running), style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary)
                            }
                        }
                    }
                }
                action.userPrompt?.trim()?.takeIf { it.isNotEmpty() }?.let {
                    Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
                }
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(resultFormatLabel(action.format),
                        Modifier.background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f), RoundedCornerShape(999.dp))
                            .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(999.dp)).padding(horizontal = 10.dp, vertical = 4.dp),
                        style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (!action.usesRegisteredSource && action.url.isNotBlank()) {
                        Text(action.url, Modifier.weight(1f), style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                Column(verticalArrangement = Arrangement.spacedBy(7.dp)) {
                    nextTime?.let {
                        Text("${stringResource(R.string.scheduled_next_title)} · ${formatScheduledShortTimestamp(it)}", style = MaterialTheme.typography.labelSmall,
                            fontWeight = FontWeight.Medium, color = if (action.enabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    latestResult?.let { result ->
                        val detail = result.failureReason?.takeUnless { it == "permission_required" } ?: result.llmSummaryText
                        Surface(onClick = onResultClick, modifier = Modifier.fillMaxWidth().testTag("scheduled.result.${action.id}"),
                            shape = RoundedCornerShape(20.dp), border = BorderStroke(1.dp, NolaColors.glassBorder), color = resultStatusColor(result.status).copy(alpha = 0.08f)) {
                            Column(Modifier.padding(horizontal = 12.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                                    Box(Modifier.size(7.dp).clip(CircleShape).background(resultStatusColor(result.status)))
                                    Text(stringResource(R.string.scheduled_recent_results), style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                                    Text(stringResource(R.string.scheduled_last_run_status_format, formatScheduledShortTimestamp(result.createdAt), resultStatusLabel(result.status)),
                                        style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                if (!detail.isNullOrBlank()) Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onRunNow, enabled = !isBusy && !isRunning, modifier = Modifier.testTag("scheduled.run_now.${action.id}")) {
                        Icon(Icons.Filled.PlayArrow, null, Modifier.size(18.dp)); Spacer(Modifier.width(4.dp)); Text(stringResource(R.string.scheduled_run_now))
                    }
                    Spacer(Modifier.width(4.dp))
                    TextButton(onRequestEdit, enabled = !isBusy && !isRunning, modifier = Modifier.testTag("scheduled.edit.${action.id}")) {
                        Icon(Icons.Filled.Edit, null, Modifier.size(17.dp)); Spacer(Modifier.width(6.dp)); Text(stringResource(R.string.scheduled_edit))
                    }
                }
            }
        }
    }
}

@Composable
fun ExecutionResultRow(result: ExecutionResultEntity, onClick: () -> Unit = {}) {
    Column(Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onClick).padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(7.dp).clip(CircleShape).background(resultStatusColor(result.status)))
            Spacer(Modifier.width(9.dp))
            Column(Modifier.weight(1f)) {
                Text(result.sourceName ?: stringResource(R.string.scheduled_action_default), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(formatScheduledShortTimestamp(result.createdAt), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            NolaBadge(resultStatusLabel(result.status), tint = resultStatusColor(result.status))
        }
        val detail = result.failureReason?.takeUnless { it == "permission_required" } ?: result.llmSummaryText?.take(180)
        if (!detail.isNullOrBlank()) Text(detail, Modifier.padding(start = 16.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

private val SCHEDULE_SHORT_DATE_TIME_FMT: DateTimeFormatter = DateTimeFormatter.ofPattern("MMM dd, HH:mm")
private val SCHEDULE_FULL_DATE_TIME_FMT: DateTimeFormatter = DateTimeFormatter.ofPattern("MMM dd, yyyy · HH:mm")
private val SCHEDULE_HH_MM_FMT: DateTimeFormatter = DateTimeFormatter.ofPattern("HH:mm")

private fun formatScheduledShortTimestamp(epochMillis: Long): String = Instant.ofEpochMilli(epochMillis).atZone(ZoneId.systemDefault()).format(SCHEDULE_SHORT_DATE_TIME_FMT)
private fun formatScheduledFullTimestamp(epochMillis: Long): String = Instant.ofEpochMilli(epochMillis).atZone(ZoneId.systemDefault()).format(SCHEDULE_FULL_DATE_TIME_FMT)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ExecutionResultDetailSheet(result: ExecutionResultEntity, onOpenConversation: ((String) -> Unit)? = null, onDismiss: () -> Unit) {
    val uriHandler = LocalUriHandler.current
    var showsTechnicalDetails by rememberSaveable(result.id) { mutableStateOf(false) }
    val hasTechnicalDetails = result.backendResultId?.isNotBlank() == true || result.eventsJson.trim() !in setOf("", "[]", "{}")

    NolaModalBottomSheet(onDismissRequest = onDismiss) {
        LazyColumn(
            modifier = Modifier.widthIn(max = 760.dp).fillMaxWidth().navigationBarsPadding().padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
        ) {
            item {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Box(Modifier.size(42.dp).clip(CircleShape).background(resultStatusColor(result.status).copy(alpha = 0.12f)), contentAlignment = Alignment.Center) {
                        Icon(Icons.Filled.Schedule, null, tint = resultStatusColor(result.status))
                    }
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(result.sourceName ?: stringResource(R.string.scheduled_action_default), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
                        Text(stringResource(R.string.scheduled_result_detail_title), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    NolaBadge(resultStatusLabel(result.status), tint = resultStatusColor(result.status))
                }
            }
            val sessionId = result.journalSessionId
            if (sessionId != null && onOpenConversation != null) item {
                TextButton({ onDismiss(); onOpenConversation(sessionId) }, Modifier.testTag("scheduled.result.openConversation")) { Text(stringResource(R.string.activity_open_source)) }
            }
            result.failureReason?.takeIf { it.isNotBlank() && it != "permission_required" }?.let { failure ->
                item { NolaCard { Text(stringResource(R.string.scheduled_result_failure_reason), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.error); SelectionContainer { Text(failure, style = MaterialTheme.typography.bodyMedium) } } }
            }
            result.llmSummaryText?.takeIf { it.isNotBlank() }?.let { summary ->
                item { NolaCard { Text(stringResource(R.string.scheduled_result_summary), style = MaterialTheme.typography.titleSmall); SelectionContainer { MarkdownRenderer(summary) } } }
            }
            item {
                NolaCard {
                    Text(stringResource(R.string.scheduled_result_run_information), style = MaterialTheme.typography.titleSmall)
                    ExecutionResultInfoRow(stringResource(R.string.scheduled_result_source), result.sourceName ?: stringResource(R.string.scheduled_action_default))
                    result.sourceFormat?.takeIf { it.isNotBlank() }?.let { ExecutionResultInfoRow(stringResource(R.string.scheduled_result_format), resultFormatLabel(it)) }
                    result.scheduledAt?.let { ExecutionResultInfoRow(stringResource(R.string.scheduled_result_scheduled_at), formatScheduledFullTimestamp(it)) }
                    result.journalCompletedAt?.let { ExecutionResultInfoRow(stringResource(R.string.scheduled_result_completed_at), formatScheduledFullTimestamp(it)) }
                    result.sourceUrl?.takeIf { it.isNotBlank() && !result.sourceFormat.equals("data_source", true) }?.let { url ->
                        if (url.startsWith("https://", true) || url.startsWith("http://", true)) {
                            val linkContext = LocalContext.current
                            TextButton({
                                runCatching { uriHandler.openUri(url) }.onFailure { Toast.makeText(linkContext, linkContext.getString(R.string.common_open_link_failed), Toast.LENGTH_SHORT).show() }
                            }) { Text(stringResource(R.string.scheduled_result_open_source)) }
                        } else ExecutionResultInfoRow(stringResource(R.string.scheduled_result_local_location), url)
                    }
                }
            }
            if (hasTechnicalDetails) item {
                NolaCard {
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(8.dp))
                            .clickable(role = Role.Button) { showsTechnicalDetails = !showsTechnicalDetails }.padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(stringResource(R.string.scheduled_result_technical_details), style = MaterialTheme.typography.titleSmall, modifier = Modifier.weight(1f))
                        Icon(if (showsTechnicalDetails) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore,
                            stringResource(if (showsTechnicalDetails) R.string.scheduled_result_hide_technical else R.string.scheduled_result_show_technical))
                    }
                    if (showsTechnicalDetails) {
                        ExecutionResultInfoRow(stringResource(R.string.scheduled_result_id), result.id)
                        result.backendResultId?.takeIf { it.isNotBlank() }?.let { ExecutionResultInfoRow(stringResource(R.string.scheduled_result_backend_id), it) }
                        if (result.eventsJson.trim() !in setOf("", "[]", "{}")) {
                            Text(stringResource(R.string.scheduled_result_raw_events), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            SelectionContainer { Text(result.eventsJson, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                        }
                    }
                }
            }
            item {
                TextButton(onDismiss, Modifier.fillMaxWidth()) { Text(stringResource(R.string.common_close)) }
                Spacer(Modifier.height(NolaSpacing.xl))
            }
        }
    }
}

@Composable
private fun ExecutionResultInfoRow(label: String, value: String) {
    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.Top) {
        Text(label, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(0.38f))
        SelectionContainer(Modifier.weight(0.62f)) { Text(value, style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium) }
    }
}

internal fun scheduledResultNeedsAttention(status: String): Boolean =
    status.lowercase(Locale.ROOT) in setOf("failed", "partial", "incomplete", "blocked", "needs_attention")

@Composable
private fun resultStatusColor(status: String): Color = when (status.lowercase()) {
    "answered", "action_completed" -> NolaColors.success
    "incomplete", "partial", "blocked", "needs_attention" -> NolaColors.warning
    "skipped", "delegation_accepted" -> MaterialTheme.colorScheme.onSurfaceVariant
    "pending", "running" -> MaterialTheme.colorScheme.primary
    else -> MaterialTheme.colorScheme.error
}

@Composable
private fun resultStatusLabel(status: String): String = stringResource(when (status.lowercase()) {
    "answered", "action_completed" -> R.string.scheduled_result_success
    "delegation_accepted" -> R.string.scheduled_result_delegated
    "incomplete", "partial" -> R.string.scheduled_result_partial
    "blocked", "needs_attention" -> R.string.scheduled_result_needs_attention
    "cancelled" -> R.string.scheduled_result_cancelled
    "skipped" -> R.string.scheduled_result_skipped
    "pending", "running" -> R.string.scheduled_result_running
    else -> R.string.scheduled_result_failed
})

@Composable
private fun resultFormatLabel(format: String): String = when (format.lowercase(Locale.ROOT)) {
    "agent" -> stringResource(R.string.scheduled_result_format_agent)
    "data_source" -> stringResource(R.string.scheduled_result_format_data_source)
    "webhook" -> stringResource(R.string.scheduled_result_format_webhook)
    "html", "url" -> stringResource(R.string.scheduled_result_format_web)
    "search" -> stringResource(R.string.scheduled_result_format_search)
    "script" -> stringResource(R.string.scheduled_result_format_script)
    "file" -> stringResource(R.string.scheduled_result_format_file)
    "folder" -> stringResource(R.string.scheduled_result_format_folder)
    "rss" -> stringResource(R.string.scheduled_result_format_rss)
    "json" -> stringResource(R.string.scheduled_result_format_json)
    "icalendar", "calendar" -> stringResource(R.string.scheduled_result_format_calendar)
    else -> format
}

internal fun nextScheduledAt(action: ScheduledActionEntity, now: Long = System.currentTimeMillis()): Long? =
    if (!action.enabled) null else nextScheduledOccurrence(action, Instant.ofEpochMilli(now))?.toInstant()?.toEpochMilli()

@Composable
private fun scheduleDescription(action: ScheduledActionEntity): String {
    val base = scheduleFrequencyLabel(action.scheduleFrequency)
    val cron = action.cron?.trim().orEmpty()
    return if (action.scheduleFrequency == "custom_cron" && cron.isNotEmpty()) "$base · $cron" else base
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun ScheduledActionEditorSheet(
    existing: ScheduledActionEntity?,
    loadSources: suspend () -> List<AutomationSourceChoice>,
    onSave: (ScheduledActionEntity) -> Unit, onDismiss: () -> Unit,
    isSaving: Boolean = false, saveErrorMessage: String? = null, savePersistedBeforeFailure: Boolean = false,
) {
    val initialName = existing?.name.orEmpty()
    val initialFormat = existing?.format?.lowercase(Locale.ROOT) ?: "agent"
    val initialSourceId = existing?.takeIf { it.usesRegisteredSource }?.url.orEmpty()
    val initialUrl = existing?.takeUnless { it.usesRegisteredSource || initialFormat == "webhook" || initialFormat == "agent" }?.url.orEmpty()
    val initialAgentUrl = existing?.takeIf { initialFormat == "agent" }?.url.orEmpty()
    val initialPrompt = existing?.userPrompt.orEmpty()
    val initialFrequency = existing?.scheduleFrequency?.takeUnless { it == "none" } ?: "once"
    val initialWeekday = existing?.scheduledWeekday?.toString() ?: ""; val initialTime = existing?.scheduledTimeIso ?: ""
    val initialTimezone = existing?.timezone?.takeIf { it.isNotBlank() } ?: TimeZone.getDefault().id
    val initialCron = existing?.cron.orEmpty(); val initialNotifyChannelId = existing?.notifyChannelId.orEmpty()
    val draftId = rememberSaveable(existing?.id) { existing?.id ?: UUID.randomUUID().toString() }
    var name by rememberSaveable(existing?.id) { mutableStateOf(initialName) }
    var format by rememberSaveable(existing?.id) { mutableStateOf(initialFormat) }
    var userPrompt by rememberSaveable(existing?.id) { mutableStateOf(initialPrompt) }
    var webUrl by rememberSaveable(existing?.id) { mutableStateOf(initialUrl) }
    var agentUrl by rememberSaveable(existing?.id) { mutableStateOf(initialAgentUrl) }
    var manageSources by rememberSaveable { mutableStateOf(false) }
    var sourceId by rememberSaveable(existing?.id) { mutableStateOf(initialSourceId) }
    val isDataSource = format == "data_source"
    val isWebhook = format == "webhook"
    val url = when {
        isDataSource -> sourceId
        isWebhook -> ""
        format == "agent" -> agentUrl
        else -> webUrl
    }
    var sourceChoices by remember { mutableStateOf<List<AutomationSourceChoice>?>(null) }
    var sourcesFailed by remember { mutableStateOf(false) }
    var refreshSources by remember { mutableIntStateOf(0) }
    LaunchedEffect(isDataSource, refreshSources) {
        sourceChoices = null
        sourcesFailed = false
        if (isDataSource) {
            try {
                sourceChoices = loadSources()
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                sourcesFailed = true
            }
        }
    }
    val selectedSource = sourceChoices?.firstOrNull { it.id == sourceId }
    var scheduleFrequency by rememberSaveable(existing?.id) { mutableStateOf(initialFrequency) }
    var scheduledWeekday by rememberSaveable(existing?.id) { mutableStateOf(initialWeekday) }
    var scheduledTimeIso by rememberSaveable(existing?.id) { mutableStateOf(initialTime) }
    var timezone by rememberSaveable(existing?.id) { mutableStateOf(initialTimezone) }
    var cron by rememberSaveable(existing?.id) { mutableStateOf(initialCron) }
    var notifyChannelId by rememberSaveable(existing?.id) { mutableStateOf(initialNotifyChannelId) }
    var showDiscardConfirmation by rememberSaveable(existing?.id) { mutableStateOf(false) }
    var advanced by rememberSaveable(existing?.id) { mutableStateOf(initialNotifyChannelId.isNotBlank()) }
    val isDirty = name != initialName || format != initialFormat || userPrompt != initialPrompt ||
        sourceId != initialSourceId || webUrl != initialUrl || agentUrl != initialAgentUrl ||
        scheduleFrequency != initialFrequency || scheduledWeekday != initialWeekday || scheduledTimeIso != initialTime ||
        timezone != initialTimezone || cron != initialCron || notifyChannelId != initialNotifyChannelId
    val timeValidation = validateScheduleTime(scheduleFrequency, scheduledTimeIso, timezone)
    val isUrlValid = when {
        isDataSource -> selectedSource != null
        isWebhook -> false
        else -> isValidOptionalAutomationUrl(url)
    }
    val isCronValid = remember(scheduleFrequency, cron) { scheduleFrequency != "custom_cron" || isValidCronExpression(cron) }
    val isTimeValid = timeValidation is ScheduleTimeValidation.Valid
    val isTimezoneValid = runCatching { ZoneId.of(timezone) }.isSuccess
    val activeLocale = androidx.compose.ui.platform.LocalConfiguration.current.locales[0] ?: Locale.getDefault()
    val weekdayLabels = remember(activeLocale) {
        val names = DateFormatSymbols.getInstance(activeLocale).shortWeekdays
        (1..7).map { isoDay -> isoDay to names[(isoDay % 7) + 1] }
    }
    val requestDismiss = { if (!isSaving) { if (isDirty) showDiscardConfirmation = true else onDismiss() } }

    if (showDiscardConfirmation) {
        NolaConfirmDialog(
            stringResource(R.string.scheduled_discard_title), stringResource(R.string.scheduled_discard_message),
            stringResource(R.string.scheduled_discard_changes), stringResource(R.string.scheduled_keep_editing),
            onDismiss = { showDiscardConfirmation = false }, onConfirm = { showDiscardConfirmation = false; onDismiss() },
        )
    }

    if (manageSources) {
        val closeSources = {
            manageSources = false
            refreshSources += 1
        }
        Dialog(onDismissRequest = closeSources, properties = DialogProperties(usePlatformDefaultWidth = false)) {
            Surface(Modifier.fillMaxSize()) {
                Column(Modifier.safeDrawingPadding()) {
                    NolaTopAppBar(stringResource(R.string.information_sources_and_connections), onBack = closeSources)
                    DataSourcesScreen(showHeaderTitle = false)
                }
            }
        }
    }

    NolaModalBottomSheet(onDismissRequest = requestDismiss, sheetState = rememberGuardedEditorSheetState(isSaving, isDirty) { showDiscardConfirmation = true }) {
        // The sheet owns its own focus manager and input connection.
        val focusManager = LocalFocusManager.current
        val keyboard = LocalSoftwareKeyboardController.current
        val finishInput = { focusManager.clearFocus(); keyboard?.hide(); Unit }
        LazyColumn(Modifier.imePadding().navigationBarsPadding().padding(24.dp).testTag("scheduled.editor")) {
            item {
                Text(stringResource(if (existing != null) R.string.scheduled_action_editor_edit else R.string.scheduled_action_editor_new), style = MaterialTheme.typography.titleLarge)
                Spacer(Modifier.height(16.dp))
            }
            item {
                OutlinedTextField(
                    name, { name = it }, Modifier.fillMaxWidth().testTag("scheduled.name"), enabled = !isSaving, singleLine = true,
                    label = { Text(stringResource(R.string.scheduled_name)) }, placeholder = { Text(stringResource(R.string.scheduled_name_placeholder)) },
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done), keyboardActions = KeyboardActions(onDone = { finishInput() }),
                )
                Spacer(Modifier.height(8.dp))
            }
            item {
                OutlinedTextField(
                    userPrompt, { userPrompt = it }, Modifier.fillMaxWidth().testTag("scheduled-task-instruction"), enabled = !isSaving, minLines = 3,
                    label = { Text(stringResource(R.string.scheduled_task_instruction)) }, supportingText = { Text(stringResource(R.string.scheduled_task_instruction_help)) },
                )
                Spacer(Modifier.height(8.dp))
            }
            item {
                Text(stringResource(R.string.scheduled_result_format), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.height(6.dp))
                FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val formats = listOf("agent", "url", "data_source", "rss", "json", "webhook")
                    formats.forEach { value ->
                        NolaChoiceFilterChip(
                            format == value, { finishInput(); format = value }, { Text(resultFormatLabel(value)) },
                            modifier = Modifier.testTag("scheduled.format.$value"), enabled = !isSaving,
                        )
                    }
                }
                Spacer(Modifier.height(8.dp))
            }
            if (isDataSource) item {
                ScheduledSourcePicker(
                    choices = sourceChoices, selected = selectedSource, missing = sourceId.isNotBlank() && selectedSource == null,
                    failed = sourcesFailed, enabled = !isSaving, onChoose = { sourceId = it.id },
                    onRetry = { refreshSources++ }, onManage = { finishInput(); manageSources = true },
                )
                Spacer(Modifier.height(12.dp))
            } else if (isWebhook) item {
                Text(stringResource(R.string.scheduled_webhook_on_web), style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.padding(bottom = 12.dp).testTag("scheduled.webhook.help"))
            } else if (format != "agent" || initialAgentUrl.isNotBlank()) item {
                OutlinedTextField(
                    url, { if (format == "agent") agentUrl = it else webUrl = it },
                    Modifier.fillMaxWidth().testTag("scheduled.url"), enabled = !isSaving,
                    isError = url.isNotBlank() && !isUrlValid, singleLine = true,
                    supportingText = if (!isUrlValid && url.isNotBlank()) {
                        { Text(stringResource(R.string.models_endpoint_invalid_url)) }
                    } else null,
                    label = { Text(stringResource(R.string.scheduled_url)) },
                    placeholder = { Text(stringResource(R.string.scheduled_url_placeholder)) },
                )
                Spacer(Modifier.height(12.dp))
            }
            if (!isWebhook) item {
                Text(stringResource(R.string.scheduled_schedule), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.height(6.dp))
                var expanded by remember { mutableStateOf(false) }
                Box {
                    NolaDropdownBar(
                        value = scheduleFrequencyLabel(scheduleFrequency), expanded = expanded,
                        onClick = { finishInput(); expanded = true },
                        enabled = !isSaving, modifier = Modifier.testTag("scheduled.frequency"),
                    )
                    DropdownMenu(expanded, { expanded = false }, modifier = Modifier.heightIn(max = 360.dp)) {
                        SUPPORTED_AUTOMATION_FREQUENCIES.forEach { value ->
                            DropdownMenuItem(
                                text = { Text(scheduleFrequencyLabel(value)) },
                                modifier = Modifier.testTag("scheduled.frequency.$value"),
                                trailingIcon = if (scheduleFrequency == value) { { Icon(Icons.Filled.Check, null) } } else null,
                                onClick = {
                                    expanded = false
                                    if (scheduleFrequency != value) {
                                        scheduledTimeIso = when {
                                            value == "once" -> scheduleLocalTime(scheduledTimeIso, timezone)?.let { time ->
                                                LocalDate.now(runCatching { ZoneId.of(timezone) }.getOrDefault(ZoneId.systemDefault())).atTime(time).toString()
                                            }.orEmpty()
                                            automationFrequencyNeedsTime(value) -> scheduleLocalTime(scheduledTimeIso, timezone)?.format(SCHEDULE_HH_MM_FMT).orEmpty()
                                            else -> ""
                                        }
                                        scheduleFrequency = value
                                    }
                                },
                            )
                        }
                    }
                }
                if (scheduleFrequency in SUPPORTED_AUTOMATION_FREQUENCIES) {
                    Spacer(Modifier.height(8.dp))
                    if (scheduleFrequency == "weekly") {
                        Text(stringResource(R.string.scheduled_weekday_label), style = MaterialTheme.typography.labelLarge)
                        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            weekdayLabels.forEach { (day, label) ->
                                NolaChoiceFilterChip(scheduledWeekday == day.toString(), { scheduledWeekday = day.toString() }, { Text(label) }, enabled = !isSaving)
                            }
                        }
                        Spacer(Modifier.height(8.dp))
                    }
                    if (scheduleFrequency == "custom_cron") {
                        OutlinedTextField(
                            cron, { cron = it }, Modifier.fillMaxWidth().testTag("schedule-cron"), enabled = !isSaving,
                            isError = cron.isNotBlank() && !isCronValid, singleLine = true,
                            label = { Text(stringResource(R.string.scheduled_cron_label)) }, placeholder = { Text("0 */2 * * 1-5") },
                            supportingText = if (cron.isNotBlank() && !isCronValid) { { Text(stringResource(R.string.scheduled_cron_invalid)) } } else null,
                        )
                        Spacer(Modifier.height(8.dp))
                    }
                    if (scheduleFrequency == "manual") {
                        Text(stringResource(R.string.scheduled_manual_hint), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface)
                    } else ScheduleTimeFields(scheduleFrequency, scheduledTimeIso, timezone, enabled = !isSaving) { t, z -> scheduledTimeIso = t; timezone = z }
                } else Text(stringResource(R.string.scheduled_frequency_unsupported, scheduleFrequency), color = MaterialTheme.colorScheme.error)
                Spacer(Modifier.height(8.dp))
                TextButton(
                    onClick = { advanced = !advanced },
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = !isSaving,
                ) {
                    Text(stringResource(R.string.models_advanced_settings))
                    Spacer(Modifier.weight(1f))
                    Icon(if (advanced) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore, null)
                }
                if (advanced) {
                    OutlinedTextField(
                        notifyChannelId, { notifyChannelId = it }, Modifier.fillMaxWidth().testTag("schedule-notify-channel"),
                        enabled = !isSaving, singleLine = true,
                        label = { Text(stringResource(R.string.scheduled_notify_channel_id)) },
                        placeholder = { Text(stringResource(R.string.scheduled_notify_channel_id_placeholder)) },
                    )
                }
                Spacer(Modifier.height(16.dp))
            }
            item {
                saveErrorMessage?.let { msg ->
                    Text(stringResource(if (savePersistedBeforeFailure) R.string.scheduled_save_partial else R.string.scheduled_save_failed),
                        color = MaterialTheme.colorScheme.error, modifier = Modifier.testTag("schedule-save-error"))
                    if (msg.isNotBlank()) Text(msg, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                    Spacer(Modifier.height(8.dp))
                }
                val canSave = !isSaving && name.isNotBlank() && userPrompt.isNotBlank() && isUrlValid && isTimeValid && isCronValid && isTimezoneValid &&
                    (scheduleFrequency != "weekly" || scheduledWeekday.toIntOrNull() in 1..7)
                if (!canSave && !isSaving && isUrlValid) {
                    Text(stringResource(R.string.scheduled_required_fields_hint), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface)
                    Spacer(Modifier.height(8.dp))
                }
                NolaActionButton(
                    onClick = {
                        onSave(ScheduledActionEntity(
                            id = draftId, localUserId = existing?.localUserId ?: "local", name = name, url = url.trim(), format = format,
                            userPrompt = userPrompt.trim().takeIf { it.isNotBlank() }, scheduleFrequency = scheduleFrequency,
                            scheduledWeekday = scheduledWeekday.toIntOrNull(),
                            scheduledTimeIso = (timeValidation as? ScheduleTimeValidation.Valid)?.wireValue?.takeIf { it.isNotBlank() },
                            timezone = timezone, cron = cron.trim().takeIf { scheduleFrequency == "custom_cron" && it.isNotEmpty() },
                            notifyChannelId = notifyChannelId.trim().takeIf { it.isNotEmpty() }, enabled = existing?.enabled ?: true,
                            backendSourceId = existing?.backendSourceId, createdAt = existing?.createdAt ?: System.currentTimeMillis(),
                        ))
                    },
                    enabled = canSave, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("schedule-save"),
                ) { Text(stringResource(if (isSaving) R.string.scheduled_saving else R.string.common_save)) }
                TextButton(requestDismiss, enabled = !isSaving, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.common_cancel)) }
                Spacer(Modifier.height(32.dp))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ScheduledSourcePicker(
    choices: List<AutomationSourceChoice>?,
    selected: AutomationSourceChoice?,
    missing: Boolean,
    failed: Boolean,
    enabled: Boolean,
    onChoose: (AutomationSourceChoice) -> Unit,
    onRetry: () -> Unit,
    onManage: () -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    if (choices == null && !failed) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            Text(stringResource(R.string.scheduled_sources_loading))
        }
        return
    }
    if (failed || choices.isNullOrEmpty() || missing) {
        Text(
            stringResource(when {
                failed -> R.string.scheduled_sources_failed
                missing -> R.string.scheduled_source_reselect
                else -> R.string.scheduled_sources_empty
            }),
            style = MaterialTheme.typography.bodyMedium,
            color = if (missing || failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 4.dp)) {
            TextButton(onManage, enabled = enabled, modifier = Modifier.testTag("scheduled.source.manage")) {
                Text(stringResource(R.string.scheduled_source_manage))
            }
            TextButton(onRetry, enabled = enabled, modifier = Modifier.testTag("scheduled.source.retry")) {
                Text(stringResource(if (failed) R.string.common_retry else R.string.data_sources_action_refresh))
            }
        }
    }
    if (!choices.isNullOrEmpty()) {
        Box {
            NolaDropdownBar(
                value = selected?.name ?: stringResource(R.string.scheduled_source_choose),
                expanded = expanded, onClick = { expanded = true },
                modifier = Modifier.testTag("scheduled.source"), enabled = enabled,
            )
            DropdownMenu(expanded, { expanded = false }, modifier = Modifier.heightIn(max = 320.dp)) {
                choices.forEach { source ->
                    key(source.id) {
                        DropdownMenuItem(
                            text = {
                                Column {
                                    Text(source.name, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                    if (source.localOnly) {
                                        Text(stringResource(R.string.data_sources_cloud_local_only), style = MaterialTheme.typography.bodySmall)
                                    }
                                }
                            },
                            onClick = { onChoose(source); expanded = false },
                            trailingIcon = if (source.id == selected?.id) { { Icon(Icons.Filled.Check, null) } } else null,
                        )
                    }
                }
            }
        }
        if (selected?.localOnly == true) {
            Text(stringResource(R.string.scheduled_source_local_only), style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.padding(top = 6.dp))
        }
    }
}

internal fun scheduleFrequencyLabelRes(value: String): Int = when (value) {
    "once" -> R.string.scheduled_once; "daily" -> R.string.scheduled_daily; "weekdays" -> R.string.scheduled_weekdays
    "weekly" -> R.string.scheduled_weekly; "monthly" -> R.string.scheduled_monthly; "hourly" -> R.string.scheduled_hourly
    "every_30m" -> R.string.scheduled_every_30m; "every_15m" -> R.string.scheduled_every_15m; "every_5m" -> R.string.scheduled_every_5m
    "custom_cron" -> R.string.scheduled_custom_cron; "manual" -> R.string.scheduled_manual
    else -> R.string.scheduled_frequency_unsupported
}

@Composable
private fun scheduleFrequencyLabel(value: String): String = stringResource(scheduleFrequencyLabelRes(value))

/** URL is optional for prompt-only automations; when provided it must be an http(s) URL with a host. */
internal fun isValidOptionalAutomationUrl(raw: String): Boolean {
    val value = raw.trim()
    if (value.isEmpty()) return true
    val uri = runCatching { URI(value) }.getOrNull() ?: return false
    return (uri.scheme.equals("http", true) || uri.scheme.equals("https", true)) && !uri.host.isNullOrBlank()
}

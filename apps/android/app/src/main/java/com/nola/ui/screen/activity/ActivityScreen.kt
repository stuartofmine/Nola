// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.activity

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.local.OnCoreChange
import com.nola.domain.model.ConversationTitlePresentationPolicy
import com.nola.ui.components.*
import com.nola.ui.screen.chat.formatTaskExecutionTarget
import com.nola.ui.theme.NolaIcons
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.delay

@Composable
internal fun WorkbenchHeader(
    library: Boolean, switchSection: () -> Unit, refresh: () -> Unit, refreshEnabled: Boolean,
    onOpenPlans: (() -> Unit)?, pending: Int = 0,
) {
    Column(Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(horizontal = nolaPageGutter())) {
        NolaRootPageTitle(stringResource(R.string.tab_workbench)) { ActivityActions(refresh, refreshEnabled, onOpenPlans) }
        NolaSlidingTabs(
            items = listOf(false, true), selected = library,
            title = { stringResource(if (it) R.string.tab_information else R.string.tab_activity) },
            tag = { if (it) "workbench.library" else "workbench.activity" },
            count = { if (it) 0 else pending },
            modifier = Modifier.padding(top = 8.dp, bottom = 4.dp),
        ) { if (it != library) switchSection() }
    }
}

@Composable
private fun ActivityActions(refresh: () -> Unit, refreshEnabled: Boolean, onOpenPlans: (() -> Unit)?) {
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = refresh, enabled = refreshEnabled, modifier = Modifier.size(48.dp)) {
            Icon(NolaIcons.Refresh, stringResource(R.string.common_refresh), Modifier.size(19.dp))
        }
        if (onOpenPlans != null) {
            IconButton(onClick = onOpenPlans, modifier = Modifier.size(48.dp)) {
                Icon(painterResource(R.drawable.nola_calendar), stringResource(R.string.scheduled_title), Modifier.size(19.dp))
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun ActivityScreen(
    onOpenConversation: (String) -> Unit,
    onOpenPlans: (() -> Unit)? = null,
    showHeaderTitle: Boolean = true,
    viewModel: ActivityViewModel = hiltViewModel(),
    onShowLibrary: (() -> Unit)? = null,
) {
    val gutter = nolaPageGutter()
    val state by viewModel.state.collectAsStateWithLifecycle()
    val detail by viewModel.detail.collectAsStateWithLifecycle()
    var selectedTab by rememberSaveable { mutableStateOf("all") }
    var confirming by remember { mutableStateOf<ActivityAction?>(null) }
    val source: String? = if (selectedTab == "automation") "background" else null
    val needsResponse = selectedTab == "attention"
    val section = selectedTab.takeIf { it == "running" || it == "attention" }
    fun refresh() = viewModel.refresh(source, needsResponse, "", section)
    LifecycleResumeEffect(source, needsResponse, section) {
        viewModel.resume(source, needsResponse, "", section)
        onPauseOrDispose { }
    }
    OnCoreChange("activity", "automations", "goals") { viewModel.follow() }
    val fallbackTitle = stringResource(R.string.conversation_untitled)
    val sections = remember(state.entries) { state.entries.groupBy { it.section } }
    val allAttentionEntries = sections["attention"].orEmpty()
    val allRunningEntries = sections["running"].orEmpty()
    val allBriefingEntries = remember(state.entries) {
        state.entries.filter { it.section != "attention" && it.section != "running" }
    }
    val visibleAttention = if (selectedTab == "running") emptyList() else allAttentionEntries
    val visibleRunning = if (selectedTab == "attention") emptyList() else allRunningEntries
    val visibleBriefings = if (selectedTab == "attention" || selectedTab == "running") emptyList() else allBriefingEntries
    val hasVisibleEntries = visibleAttention.isNotEmpty() || visibleRunning.isNotEmpty() || visibleBriefings.isNotEmpty()

    Column(Modifier.fillMaxSize().imePadding(), horizontalAlignment = Alignment.CenterHorizontally) {
        if (onShowLibrary != null) {
            WorkbenchHeader(false, onShowLibrary, ::refresh, !state.loading, onOpenPlans)
        } else if (showHeaderTitle) {
            NolaRootPageTitle(
                stringResource(R.string.activity_title),
                Modifier.widthIn(max = 720.dp).padding(horizontal = gutter),
            ) {
                ActivityActions(::refresh, !state.loading, onOpenPlans)
            }
        } else {
            Row(
                modifier = Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(horizontal = gutter, vertical = 6.dp),
                horizontalArrangement = Arrangement.End,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                ActivityActions(::refresh, !state.loading, onOpenPlans)
            }
        }
        LazyColumn(
            Modifier.widthIn(max = 720.dp).weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(start = gutter, end = gutter, bottom = 20.dp),
        ) {
            item(key = "activity_controls", contentType = "controls") {
                NolaFilterBar(
                    items = listOf("all", "attention", "running", "automation"),
                    selected = selectedTab,
                    title = { section ->
                        stringResource(when (section) {
                            "attention" -> R.string.activity_tab_attention
                            "running" -> R.string.activity_tab_running
                            "automation" -> R.string.activity_tab_automation
                            else -> R.string.activity_all
                        })
                    },
                    tag = { "activity.source.$it" },
                    count = { section ->
                        when (section) {
                            "attention" -> state.pendingCount
                            "running" -> allRunningEntries.size
                            else -> 0
                        }
                    },
                ) { selectedTab = it }
            }

            state.actionError?.let { error ->
                item(key = "activity_action_error", contentType = "error") {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(error, Modifier.weight(1f), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
                        IconButton(onClick = viewModel::dismissActionError) { Icon(NolaIcons.Close, stringResource(R.string.common_close), Modifier.size(18.dp)) }
                    }
                }
            }

            if (state.hasLoaded && !state.failed && !hasVisibleEntries) {
                item(key = "activity_empty", contentType = "empty") {
                    val title = when (selectedTab) {
                        "attention" -> R.string.activity_guide_attention
                        "running" -> R.string.activity_guide_running
                        "automation" -> R.string.activity_guide_background
                        else -> R.string.activity_empty
                    }
                    NolaEmptyState(
                        icon = if (selectedTab == "attention") NolaIcons.CheckCircle else NolaIcons.Automation,
                        title = stringResource(title),
                        message = if (selectedTab == "all") stringResource(R.string.activity_guide_detail) else null,
                    ) {
                        if (onOpenPlans != null && (selectedTab == "all" || selectedTab == "automation")) {
                            NolaEmptyAction(stringResource(R.string.activity_view_automations), painterResource(R.drawable.nola_calendar), onOpenPlans)
                        }
                        if (selectedTab != "all") {
                            TextButton(onClick = { selectedTab = "all" }) {
                                Text(stringResource(R.string.notifications_reset_filters))
                            }
                        }
                    }
                }
            }

            fun section(name: String, title: Int, entries: List<ActivityEntry>, link: (() -> Unit)? = null) {
                if (entries.isEmpty()) return
                item(key = "section_$name", contentType = "section_header") { ActivitySectionHeader(stringResource(title), link) }
                itemsIndexed(entries, key = { _, entry -> "${name}_${entry.run_id}" }, contentType = { _, _ -> "row" }) { index, entry ->
                    val open = { if (entry.conversation_id.isNotBlank()) onOpenConversation(entry.conversation_id) else viewModel.open(entry) }
                    Column(Modifier.nolaGroupItem(first = index == 0, last = index == entries.lastIndex)) {
                        if (index > 0) NolaGroupDivider(ACTIVITY_TEXT_INSET)
                        ActivityRow(entry, fallbackTitle, onClick = { if (name == "running") open() else viewModel.open(entry) }) { action ->
                            when {
                                action.id == "open_conversation" -> open()
                                action.confirm == null -> viewModel.executeCardAction(action)
                                else -> confirming = action
                            }
                        }
                    }
                }
            }
            section("attention", R.string.activity_section_attention, visibleAttention)
            section("running", R.string.activity_section_running, visibleRunning)
            section("outcome", R.string.activity_section_briefings, visibleBriefings, onOpenPlans)

            if (state.failed) item(key = "activity_error", contentType = "error") {
                Text(stringResource(R.string.activity_read_failed), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = viewModel::retry) { Text(stringResource(R.string.common_retry)) }
            }
            if ((!state.hasLoaded && !state.failed) || state.loadingMore) {
                item(key = "activity_loading", contentType = "loading") {
                    CircularProgressIndicator(Modifier.size(24.dp), color = MaterialTheme.colorScheme.onSurface)
                }
            }
            if (state.cursor != null && !state.loading && !state.loadingMore && !state.failed) {
                item(key = "activity_load_more", contentType = "load_more") {
                    TextButton(onClick = viewModel::loadMore) { Text(stringResource(R.string.activity_load_more)) }
                }
            }
        }
    }

    confirming?.let { action ->
        val question = action.confirm ?: return@let
        NolaAlertDialog(
            onDismissRequest = { confirming = null },
            title = { Text(question.title) },
            text = { Text(question.text) },
            confirmButton = {
                NolaActionButton(onClick = { confirming = null; viewModel.executeCardAction(action) }, destructive = true, modifier = Modifier.heightIn(min = 44.dp)) { Text(action.label) }
            },
            dismissButton = { TextButton(onClick = { confirming = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }

    detail?.let { selected ->
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        var showTechnicalDetails by remember(selected.entry.run_id) { mutableStateOf(false) }
        com.nola.ui.components.NolaModalBottomSheet(onDismissRequest = viewModel::closeDetail, sheetState = sheetState) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = LocalConfiguration.current.screenHeightDp.dp * 0.88f)
                    .navigationBarsPadding()
                    .padding(horizontal = 20.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(bottom = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        resolveActivityDisplayTitle(
                            selected.detail?.entry?.title ?: selected.entry.title,
                            selected.detail?.entry?.conversation_id ?: selected.entry.conversation_id,
                            fallbackTitle,
                        ),
                        style = MaterialTheme.typography.titleLarge,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(onClick = viewModel::closeDetail) {
                        Icon(NolaIcons.Close, contentDescription = stringResource(R.string.common_close))
                    }
                }
                Column(
                    modifier = Modifier
                        .weight(1f, fill = false)
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    if (selected.loading) {
                        CircularProgressIndicator(Modifier.size(24.dp), color = MaterialTheme.colorScheme.onSurface)
                    } else if (selected.failed) {
                        Text(stringResource(R.string.activity_read_failed), color = MaterialTheme.colorScheme.error)
                        TextButton(onClick = { viewModel.open(selected.entry) }) { Text(stringResource(R.string.common_retry)) }
                    } else selected.detail?.let { value ->
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            if (value.entry.needs_response) {
                                NolaBadge(text = stringResource(R.string.activity_needs_response), tint = NolaColors.warning)
                            }
                            NolaBadge(text = stringResource(activityStatus(value.entry.status)), tint = activityStatusTint(value.entry.status))
                            NolaBadge(text = stringResource(activitySource(value.entry.source)), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        val activeLocale = androidx.compose.ui.platform.LocalConfiguration.current.locales[0] ?: java.util.Locale.getDefault()
                        val detailDateFormat = remember(activeLocale) {
                            DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT, activeLocale)
                        }
                        if (value.entry.created_at_ms > 0) Text(
                            detailDateFormat.format(Date(value.entry.created_at_ms)),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        value.explanation?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                        value.result_text?.takeIf { it.isNotBlank() }?.let { MarkdownRenderer(it) }
                        if (value.result_has_more) {
                            Text(stringResource(R.string.activity_result_more), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        if (value.source_conversation_id != null && value.review_in_source) {
                            Text(stringResource(R.string.activity_review_source), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        if (value.source_conversation_id == null) {
                            Text(stringResource(R.string.activity_source_unavailable), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        NolaDisclosureBar(
                            title = stringResource(R.string.activity_technical_details),
                            expanded = showTechnicalDetails,
                            onToggle = { showTechnicalDetails = !showTechnicalDetails },
                        )
                        AnimatedVisibility(
                            visible = showTechnicalDetails,
                            enter = nolaDisclosureEnter(),
                            exit = nolaDisclosureExit(),
                        ) {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(stringResource(R.string.activity_execution_boundary), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                Text(stringResource(R.string.activity_execution_host), style = MaterialTheme.typography.labelMedium)
                                Text(value.execution_host_id ?: stringResource(R.string.activity_host_unknown), style = MaterialTheme.typography.bodySmall)
                                Text(stringResource(R.string.activity_context_scope), style = MaterialTheme.typography.labelMedium)
                                Text(
                                    stringResource(
                                        when (value.context_scope) {
                                            "task" -> R.string.activity_context_task
                                            "conversation" -> R.string.activity_context_conversation
                                            else -> R.string.activity_context_unavailable
                                        },
                                    ),
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                        }
                        Spacer(Modifier.height(12.dp))
                    } ?: Text(stringResource(R.string.activity_unavailable))
                }
                val sourceConvId = selected.detail?.source_conversation_id
                if (sourceConvId != null) {
                    HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                    Box(modifier = Modifier.fillMaxWidth().padding(vertical = 12.dp)) {
                        NolaPrimaryButton(
                            text = stringResource(if (selected.entry.source == "automation")
                                R.string.activity_run_open else R.string.activity_open_source),
                            onClick = { viewModel.closeDetail(); onOpenConversation(sourceConvId) },
                        )
                    }
                }
            }
        }
    }
}

internal fun resolveActivityDisplayTitle(
    rawTitle: String?,
    conversationId: String?,
    fallback: String,
): String {
    val normalized = rawTitle.orEmpty().trim()
    if (normalized.isEmpty()) return fallback
    return ConversationTitlePresentationPolicy.displayTitle(normalized, conversationId, fallback)
}

@Composable
private fun activityStatusTint(status: String): Color = when (status) {
    "answered", "completed", "action_completed", "running" -> NolaColors.success
    "waiting_input", "blocked", "incomplete" -> NolaColors.warning
    "failed", "error" -> MaterialTheme.colorScheme.error
    else -> MaterialTheme.colorScheme.onSurfaceVariant
}

private fun activitySource(source: String): Int = when (source) {
    "agent" -> R.string.activity_agent
    "automation" -> R.string.activity_tab_automation
    else -> R.string.tab_chat
}

private fun activityStatus(status: String): Int = when (status) {
    "running" -> R.string.activity_status_running
    "waiting_input", "waiting" -> R.string.activity_status_waiting
    "answered", "completed" -> R.string.activity_status_completed
    "action_completed" -> R.string.activity_status_action_completed
    "delegation_accepted" -> R.string.activity_status_delegated
    "queued" -> R.string.activity_status_queued
    "cancelled" -> R.string.activity_status_cancelled
    "blocked" -> R.string.activity_status_blocked
    "incomplete" -> R.string.activity_status_incomplete
    "failed", "error" -> R.string.chat_host_tool_status_failed
    else -> R.string.activity_status_other
}

private fun formatElapsedDuration(startedAtMs: Long, nowMs: Long = System.currentTimeMillis()): String {
    val elapsedSec = ((nowMs - startedAtMs).coerceAtLeast(0L) / 1000L)
    val mins = elapsedSec / 60L
    val secs = elapsedSec % 60L
    return if (mins >= 60L) {
        val hours = mins / 60L
        val remMins = mins % 60L
        String.format(java.util.Locale.US, "%d:%02d:%02d", hours, remMins, secs)
    } else {
        String.format(java.util.Locale.US, "%02d:%02d", mins, secs)
    }
}

/** The dot and its gap: text and hairlines start here. */
private val ACTIVITY_TEXT_INSET = NolaSpacing.lg + 18.dp

@Composable
private fun ActivitySectionHeader(title: String, openPlans: (() -> Unit)?) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(start = NolaSpacing.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, Modifier.weight(1f).semantics { heading() }, style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (openPlans != null) Row(
            Modifier.clip(RoundedCornerShape(NolaRadius.sm)).clickable(role = Role.Button, onClick = openPlans)
                .heightIn(min = 40.dp).padding(horizontal = NolaSpacing.xs),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.xs),
        ) {
            Text(stringResource(R.string.activity_view_automations), style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
            NolaPageChevron()
        }
    }
}

/** One row for every kind of activity: what it is, what it says, where and when it ran, and what Core offers to do. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ActivityRow(entry: ActivityEntry, fallbackTitle: String, onClick: () -> Unit, act: (ActivityAction) -> Unit) {
    val failed = entry.status == "failed" || entry.status == "error"
    val running = entry.section == "running"
    val summary = entry.displaySummary().ifBlank { if (running) stringResource(activityStatus(entry.status)) else "" }
    val time = if (running) {
        val now by produceState(System.currentTimeMillis(), entry.run_id) {
            while (true) { delay(1000L); value = System.currentTimeMillis() }
        }
        formatElapsedDuration(entry.created_at_ms, now)
    } else nolaRelativeTime(entry.created_at_ms)
    val meta = listOfNotNull(
        formatTaskExecutionTarget(entry.execution_backend ?: entry.backend, entry.resolved_model),
        stringResource(R.string.activity_tab_automation).takeIf { entry.source == "automation" },
        entry.branch?.takeIf { it.isNotBlank() },
        entry.count?.takeIf { it > 1 }?.let { "×$it" },
        time,
    ).joinToString(" · ")
    Column(
        Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onClick).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
        verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.align(Alignment.Top).padding(top = 9.dp).size(7.dp).background(when {
                failed -> MaterialTheme.colorScheme.error
                running -> NolaColors.success
                entry.section == "attention" -> NolaColors.warning
                else -> NolaColors.hairlineBorder
            }, CircleShape))
            Column(Modifier.weight(1f).padding(start = 11.dp, end = NolaSpacing.md), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(resolveActivityDisplayTitle(entry.title, entry.conversation_id, fallbackTitle),
                    style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                if (summary.isNotEmpty()) Text(summary, style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(meta, style = MaterialTheme.typography.labelSmall.tabular, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            NolaPageChevron()
        }
        if (running) LinearProgressIndicator(
            Modifier.padding(start = 18.dp).fillMaxWidth().height(3.dp).clip(CircleShape),
            color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.65f), trackColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f),
        ) else if (entry.actions.isNotEmpty()) FlowRow(
            Modifier.padding(start = 18.dp), horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs),
        ) {
            entry.actions.forEach { action ->
                // One offer alone needs no emphasis: a list of filled buttons has none.
                val primary = action.style == "primary" && entry.actions.size > 1
                Button(
                    { act(action) }, Modifier.heightIn(min = 40.dp), shape = NolaDialogTokens.buttonShape, elevation = nolaFlatButtonElevation(),
                    colors = if (primary) nolaPrimaryButtonColors() else nolaOptionButtonColors(),
                    border = if (primary) nolaPrimaryButtonBorder() else nolaOptionButtonBorder(),
                    contentPadding = PaddingValues(horizontal = 14.dp, vertical = 6.dp),
                ) {
                    Text(action.label, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Medium,
                        color = if (action.style == "destructive") MaterialTheme.colorScheme.error else Color.Unspecified)
                }
            }
        }
    }
}

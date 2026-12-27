// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.activity

import android.text.format.DateUtils
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.domain.model.ConversationTitlePresentationPolicy
import com.nola.ui.components.MarkdownRenderer
import com.nola.ui.components.NolaBadge
import com.nola.ui.components.NolaColors
import com.nola.ui.components.tabular
import com.nola.ui.components.NolaDisclosureBar
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaListTab
import com.nola.ui.components.NolaListTabs
import com.nola.ui.components.NolaSlidingTabs
import com.nola.ui.components.NolaPrimaryButton
import com.nola.ui.components.NolaRootPageTitle
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.components.nolaPageGutter
import com.nola.ui.screen.chat.TaskExecutionTargetPill
import com.nola.ui.screen.chat.formatTaskExecutionTarget
import com.nola.ui.theme.NolaContinuousShape
import com.nola.ui.theme.nolaSurface
import java.text.DateFormat
import java.util.Date

@Composable
internal fun WorkbenchHeader(
    library: Boolean, switchSection: () -> Unit, refresh: () -> Unit, refreshEnabled: Boolean,
    onOpenPlans: (() -> Unit)?, pending: Int = 0,
) {
    Row(
        Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(horizontal = nolaPageGutter(), vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        NolaSlidingTabs(
            items = listOf(false, true), selected = library,
            title = { stringResource(if (it) R.string.tab_information else R.string.tab_activity) },
            tag = { if (it) "workbench.library" else "workbench.activity" },
            count = { if (it) 0 else pending },
            modifier = Modifier.weight(1f),
        ) { if (it != library) switchSection() }
        ActivityActions(refresh, refreshEnabled, onOpenPlans)
    }
}

@Composable
private fun ActivityActions(refresh: () -> Unit, refreshEnabled: Boolean, onOpenPlans: (() -> Unit)?) {
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = refresh, enabled = refreshEnabled, modifier = Modifier.size(48.dp)) {
            Icon(Icons.Filled.Refresh, stringResource(R.string.common_refresh), Modifier.size(19.dp))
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
    val source: String? = if (selectedTab == "automation") "background" else null
    val needsResponse = selectedTab == "attention"
    val section = selectedTab.takeIf { it == "running" || it == "attention" }
    fun refresh() = viewModel.refresh(source, needsResponse, "", section)
    LifecycleResumeEffect(source, needsResponse, section) {
        viewModel.resume(source, needsResponse, "", section)
        onPauseOrDispose { }
    }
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
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f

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
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item(key = "activity_controls", contentType = "controls") {
                NolaListTabs {
                    NolaListTab(
                        label = stringResource(R.string.activity_all),
                        selected = selectedTab == "all",
                        onSelect = { selectedTab = "all" },
                        tabWeight = 1f,
                    )
                    NolaListTab(
                        label = stringResource(R.string.activity_tab_attention),
                        selected = selectedTab == "attention",
                        onSelect = { selectedTab = "attention" },
                        count = state.pendingCount,
                        tabWeight = 1.25f,
                    )
                    NolaListTab(
                        label = stringResource(R.string.activity_tab_running),
                        selected = selectedTab == "running",
                        onSelect = { selectedTab = "running" },
                        count = allRunningEntries.size,
                        tabWeight = 1.2f,
                    )
                    NolaListTab(
                        label = stringResource(R.string.activity_tab_automation),
                        selected = selectedTab == "automation",
                        onSelect = { selectedTab = "automation" },
                        tabWeight = 1.2f,
                    )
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
                        icon = if (selectedTab == "attention") Icons.Filled.CheckCircle else Icons.Filled.History,
                        title = stringResource(title),
                        message = if (selectedTab == "all") stringResource(R.string.activity_guide_detail) else null,
                    ) {
                        if (onOpenPlans != null && (selectedTab == "all" || selectedTab == "automation")) {
                            OutlinedButton(onClick = onOpenPlans) {
                                Icon(painterResource(R.drawable.nola_calendar), null, Modifier.size(18.dp))
                                Spacer(Modifier.width(8.dp))
                                Text(stringResource(R.string.activity_view_automations))
                            }
                        }
                        if (selectedTab != "all") {
                            TextButton(onClick = { selectedTab = "all" }) {
                                Text(stringResource(R.string.notifications_reset_filters))
                            }
                        }
                    }
                }
            }

            // Priority 1: Needs Your Attention (amber hairline border, monochrome inverted action buttons; hidden when empty)
            if (visibleAttention.isNotEmpty()) {
                item(key = "sec_attention", contentType = "section_header") {
                    ActivitySectionHeader(
                        title = stringResource(R.string.activity_section_attention),
                        dotColor = NolaColors.warning,
                    )
                }
                items(visibleAttention, key = { "att_${it.run_id}" }, contentType = { "activity_card" }) { entry ->
                    ActivityGlassCard(
                        entry = entry,
                        fallbackTitle = fallbackTitle,
                        isDark = isDark,
                        onOpenDetail = { viewModel.open(entry) },
                        onOpenConversation = onOpenConversation,
                        onExecuteAction = { action -> viewModel.executeCardAction(action, entry) },
                    )
                }
            }

            // Priority 2: Running Now (green live dot, title + subtitle + elapsed/status; hidden when empty)
            if (visibleRunning.isNotEmpty()) {
                item(key = "sec_running", contentType = "section_header") {
                    ActivitySectionHeader(
                        title = stringResource(R.string.activity_section_running),
                        dotColor = NolaColors.success,
                    )
                }
                items(visibleRunning, key = { "run_${it.run_id}" }, contentType = { "running_card" }) { entry ->
                    val liveNowMs by produceState(initialValue = System.currentTimeMillis(), key1 = entry.run_id) {
                        while (true) {
                            kotlinx.coroutines.delay(1000L)
                            value = System.currentTimeMillis()
                        }
                    }
                    ActivityRunningCard(
                        entry = entry,
                        nowMs = liveNowMs,
                        fallbackTitle = fallbackTitle,
                        onClick = {
                            if (entry.conversation_id.isNotBlank()) onOpenConversation(entry.conversation_id)
                            else viewModel.open(entry)
                        },
                    )
                }
            }

            if (visibleBriefings.isNotEmpty()) {
                item(key = "sec_briefings", contentType = "section_header") {
                    ActivitySectionHeader(
                        title = stringResource(R.string.activity_section_briefings),
                        dotColor = MaterialTheme.colorScheme.onSurfaceVariant,
                        trailingLabel = if (onOpenPlans != null) stringResource(R.string.activity_view_automations) else null,
                        onTrailingClick = onOpenPlans,
                    )
                }
                items(visibleBriefings, key = { "brief_${it.run_id}" }, contentType = { "briefing_row" }) { entry ->
                    ActivityBriefingRow(
                        entry = entry,
                        fallbackTitle = fallbackTitle,
                        onClick = { viewModel.open(entry) },
                    )
                }
            }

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
                        Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.common_close))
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
                        val detailDateFormat = remember(java.util.Locale.getDefault()) {
                            DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)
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

private fun activityRelativeTime(timestampMs: Long): String = DateUtils.getRelativeTimeSpanString(
    timestampMs,
    System.currentTimeMillis(),
    DateUtils.MINUTE_IN_MILLIS,
    DateUtils.FORMAT_ABBREV_RELATIVE,
).toString()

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

@Composable
private fun ActivitySectionHeader(
    title: String,
    dotColor: Color,
    trailingLabel: String? = null,
    onTrailingClick: (() -> Unit)? = null,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 6.dp, bottom = 2.dp, start = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(7.dp)
                .background(dotColor, CircleShape),
        )
        Text(
            text = title,
            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(1f),
        )
        if (trailingLabel != null && onTrailingClick != null) {
            Row(
                modifier = Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(role = Role.Button, onClick = onTrailingClick)
                    .padding(horizontal = 4.dp, vertical = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = trailingLabel,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Icon(
                    Icons.AutoMirrored.Filled.KeyboardArrowRight,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun ActivityGlassCard(
    entry: ActivityEntry,
    fallbackTitle: String,
    isDark: Boolean,
    onOpenDetail: () -> Unit,
    onOpenConversation: (String) -> Unit,
    onExecuteAction: (ActivityAction) -> Unit = {},
) {
    val isFailed = entry.status == "failed" || entry.status == "error"
    val dotColor = if (isFailed) MaterialTheme.colorScheme.error else NolaColors.warning
    val accentBorder = if (isFailed) {
        MaterialTheme.colorScheme.error.copy(alpha = if (isDark) 0.42f else 0.34f)
    } else {
        NolaColors.warning.copy(alpha = if (isDark) 0.42f else 0.34f)
    }
    // Monochrome inverted primary button colors (no AI blue)
    val monoPrimaryBg = if (isDark) Color(0xFFF4F4F5) else Color(0xFF18181B)
    val monoPrimaryFg = if (isDark) Color(0xFF09090B) else Color(0xFFFFFFFF)
    val monoSecondaryBg = MaterialTheme.colorScheme.onSurface.copy(alpha = if (isDark) 0.10f else 0.06f)

    val resolvedTitle = resolveActivityDisplayTitle(entry.title, entry.conversation_id, fallbackTitle)
    val summary = entry.displaySummary()
    val hasConversation = entry.conversation_id.isNotBlank()

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .nolaSurface(radius = 20.dp, border = accentBorder)
            .clickable(onClick = onOpenDetail)
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(7.dp)
                    .background(dotColor, CircleShape),
            )
            Text(
                text = resolvedTitle,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.titleMedium.copy(
                    fontSize = 15.5.sp,
                    lineHeight = 22.sp,
                    fontWeight = FontWeight.SemiBold,
                ),
                modifier = Modifier.weight(1f),
            )
            Text(
                text = activityRelativeTime(entry.created_at_ms),
                style = MaterialTheme.typography.labelSmall.tabular,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (summary.isNotEmpty()) {
            Text(
                text = summary,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyMedium.copy(
                    fontSize = 13.5.sp,
                    lineHeight = 20.sp,
                ),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(start = 15.dp),
            )
        }
        val routingTarget = formatTaskExecutionTarget(
            entry.execution_backend ?: entry.backend,
            entry.resolved_model,
        )
        if (routingTarget != null || !entry.branch.isNullOrBlank() || (entry.count ?: 1) > 1) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(start = 15.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                routingTarget?.let { target ->
                    TaskExecutionTargetPill(
                        text = target,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                }
                entry.count?.takeIf { it > 1 }?.let { cnt ->
                    Text(
                        text = "×$cnt",
                        style = MaterialTheme.typography.labelSmall.tabular,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier
                            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f), CircleShape)
                            .padding(horizontal = 8.dp, vertical = 2.dp),
                    )
                }
                entry.branch?.takeIf { it.isNotBlank() }?.let { branch ->
                    Text(
                        text = branch,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                }
            }
        }
        if (entry.actions.isNotEmpty()) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                entry.actions.forEach { action ->
                    val isPrimary = action.style == "primary"
                    val isDestructive = action.style == "destructive"
                    val bgColor = if (isPrimary) monoPrimaryBg else monoSecondaryBg
                    val fgColor = when {
                        isPrimary -> monoPrimaryFg
                        isDestructive -> MaterialTheme.colorScheme.error
                        else -> MaterialTheme.colorScheme.onSurface
                    }
                    val label = activityInlineActionLabel(action.id)
                    Box(
                        modifier = Modifier
                            .heightIn(min = 40.dp)
                            .clip(CircleShape)
                            .background(bgColor, CircleShape)
                            .clickable {
                                if (action.id == "open_conversation") {
                                    if (hasConversation) onOpenConversation(entry.conversation_id) else onOpenDetail()
                                } else {
                                    onExecuteAction(action)
                                }
                            }
                            .padding(horizontal = 14.dp, vertical = 8.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = label,
                            style = MaterialTheme.typography.labelMedium.copy(
                                fontWeight = if (isPrimary) FontWeight.SemiBold else FontWeight.Medium,
                            ),
                            color = fgColor,
                        )
                    }
                }
            }
        } else {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
            ) {
                val buttonLabel = when {
                    isFailed -> stringResource(R.string.common_retry)
                    else -> stringResource(R.string.activity_review_source)
                }
                Box(
                    modifier = Modifier
                        .heightIn(min = 40.dp)
                        .clip(CircleShape)
                        .background(monoPrimaryBg, CircleShape)
                        .clickable {
                            if (hasConversation) onOpenConversation(entry.conversation_id)
                            else onOpenDetail()
                        }
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = buttonLabel,
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                        color = monoPrimaryFg,
                    )
                }
            }
        }
    }
}

@Composable
private fun ActivityRunningCard(
    entry: ActivityEntry,
    nowMs: Long = System.currentTimeMillis(),
    fallbackTitle: String,
    onClick: () -> Unit,
) {
    val resolvedTitle = resolveActivityDisplayTitle(entry.title, entry.conversation_id, fallbackTitle)
    val subtitle = entry.displaySummary().ifBlank { stringResource(activityStatus(entry.status)) }
    val cardShape = NolaContinuousShape(20.dp)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(cardShape)
            .background(NolaColors.glassBrush, cardShape)
            .border(0.75.dp, NolaColors.hairlineBorder, cardShape)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(9.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(7.dp)
                    .background(NolaColors.success, CircleShape),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = resolvedTitle,
                    style = MaterialTheme.typography.titleMedium.copy(
                        fontSize = 15.sp,
                        lineHeight = 20.sp,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                text = formatElapsedDuration(entry.created_at_ms, nowMs),
                style = MaterialTheme.typography.labelMedium.tabular.copy(
                    fontWeight = FontWeight.Medium,
                ),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Icon(
                Icons.AutoMirrored.Filled.KeyboardArrowRight,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        LinearProgressIndicator(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 16.dp)
                .height(3.dp)
                .clip(CircleShape),
            color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.65f),
            trackColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f),
        )
    }
}

@Composable
private fun ActivityBriefingRow(
    entry: ActivityEntry,
    fallbackTitle: String,
    onClick: () -> Unit,
) {
    val resolvedTitle = resolveActivityDisplayTitle(entry.title, entry.conversation_id, fallbackTitle)
    val summary = entry.displaySummary()
    val tagLabel = when {
        entry.source == "automation" -> stringResource(R.string.activity_tab_automation)
        entry.tier == "highlight" || entry.tier == "important" -> stringResource(R.string.activity_tag_highlight)
        else -> stringResource(R.string.activity_tag_briefing)
    }
    val cardShape = NolaContinuousShape(18.dp)

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(cardShape)
            .background(NolaColors.glassBrush, cardShape)
            .border(0.75.dp, NolaColors.hairlineBorder, cardShape)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = tagLabel,
                    style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    modifier = Modifier
                        .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.07f), RoundedCornerShape(6.dp))
                        .padding(horizontal = 7.dp, vertical = 2.dp),
                )
                Text(
                    text = resolvedTitle,
                    style = MaterialTheme.typography.bodyMedium.copy(
                        fontSize = 14.5.sp,
                        lineHeight = 20.sp,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
            }
            if (summary.isNotEmpty()) {
                Text(
                    text = summary,
                    style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Text(
            text = activityRelativeTime(entry.created_at_ms),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
        )
        Icon(
            Icons.AutoMirrored.Filled.KeyboardArrowRight,
            contentDescription = null,
            modifier = Modifier.size(16.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

private fun activityInlineActionLabel(actionId: String): String {
    val tag = java.util.Locale.getDefault().toLanguageTag().lowercase()
    val idx = when {
        tag.startsWith("zh-hant") || tag.startsWith("zh-tw") || tag.startsWith("zh-hk") || tag.startsWith("zh-mo") -> 1
        tag.startsWith("zh") -> 0
        tag.startsWith("ja") -> 3
        tag.startsWith("ko") -> 4
        tag.startsWith("de") -> 5
        tag.startsWith("es") -> 6
        tag.startsWith("fr") -> 7
        tag.startsWith("ru") -> 8
        else -> 2
    }
    val table = when (actionId) {
        "merge_branch" -> arrayOf("合并分支", "合併分支", "Merge", "マージ", "병합", "Zusammenführen", "Fusionar", "Fusionner", "Слить")
        "discard_branch" -> arrayOf("丢弃", "捨棄", "Discard", "破棄", "삭제", "Verwerfen", "Descartar", "Abandonner", "Удалить")
        "mark_read" -> arrayOf("标为已读", "標為已讀", "Mark read", "既読", "읽음", "Gelesen", "Leído", "Lu", "Прочитано")
        "approve" -> arrayOf("批准", "核准", "Approve", "承認", "승인", "Genehmigen", "Aprobar", "Approuver", "Одобрить")
        "deny" -> arrayOf("拒绝", "拒絕", "Deny", "拒否", "거부", "Ablehnen", "Rechazar", "Refuser", "Отклонить")
        else -> arrayOf("打开会话", "開啟對話", "Open", "開く", "열기", "Öffnen", "Abrir", "Ouvrir", "Открыть")
    }
    return table[idx]
}

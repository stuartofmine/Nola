// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.screen.activity

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CalendarMonth
import androidx.compose.material.icons.filled.CardGiftcard
import androidx.compose.material.icons.filled.Checklist
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.ui.platform.LocalContext
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import com.nola.ui.theme.nolaGlassSurface
import com.nola.domain.model.ConversationTitlePresentationPolicy
import com.nola.ui.components.NolaBadge
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaDisclosureBar
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaPrimaryButton
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.components.nolaPageGutter
import com.nola.ui.components.rememberReduceMotionEnabled
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.ui.components.MarkdownRenderer
import com.nola.ui.components.NolaRootPageTitle
import java.text.DateFormat
import java.util.Date

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun ActivityScreen(
    onOpenConversation: (String) -> Unit,
    onOpenPlans: (() -> Unit)? = null,
    showHeaderTitle: Boolean = true,
    viewModel: ActivityViewModel = hiltViewModel(),
) {
    val keyboard = LocalSoftwareKeyboardController.current
    val gutter = nolaPageGutter()
    val state by viewModel.state.collectAsStateWithLifecycle()
    val detail by viewModel.detail.collectAsStateWithLifecycle()
    var selectedTab by rememberSaveable { mutableStateOf("all") }
    val source: String? = if (selectedTab == "background") "background" else null
    val needsResponse = selectedTab == "attention"
    var search by rememberSaveable { mutableStateOf("") }
    var searchDraft by rememberSaveable { mutableStateOf("") }
    fun refresh() = viewModel.refresh(source, needsResponse, search)
    fun submitSearch() { search = searchDraft; keyboard?.hide() }
    LaunchedEffect(searchDraft) {
        if (searchDraft != search) {
            kotlinx.coroutines.delay(300)
            search = searchDraft
        }
    }
    LifecycleResumeEffect(source, needsResponse, search) {
        viewModel.resume(source, needsResponse, search)
        onPauseOrDispose { }
    }
    val fallbackTitle = stringResource(R.string.conversation_untitled)
    // Strict allowlist: passive birthday/calendar/holiday feeds remain in Data Sources,
    // never cluttering the unified Actionable Result Activity view.
    val visiblePersonalItems = emptyList<PersonalAttentionItem>()
    val attentionEntries = remember(state.entries) { state.entries.filter { it.resolvedSection() == "attention" } }
    val runningEntries = remember(state.entries) { state.entries.filter { it.resolvedSection() == "running" } }
    val outcomeEntries = remember(state.entries) { state.entries.filter { it.resolvedSection() == "outcome" } }
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    Column(Modifier.fillMaxSize().imePadding(), horizontalAlignment = Alignment.CenterHorizontally) {
        val actions: @Composable () -> Unit = {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(
                    onClick = ::refresh,
                    enabled = !state.loading,
                    modifier = Modifier.size(48.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(38.dp)
                            .nolaGlassSurface(radius = 999.dp, strong = false),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(Icons.Filled.Refresh, stringResource(R.string.common_refresh), modifier = Modifier.size(19.dp))
                    }
                }
                if (onOpenPlans != null) {
                    IconButton(
                        onClick = onOpenPlans,
                        modifier = Modifier.size(48.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(38.dp)
                                .nolaGlassSurface(radius = 999.dp, strong = false),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                androidx.compose.ui.res.painterResource(R.drawable.nola_calendar),
                                stringResource(R.string.scheduled_title),
                                modifier = Modifier.size(19.dp),
                            )
                        }
                    }
                }
            }
        }
        if (showHeaderTitle) {
            NolaRootPageTitle(
                stringResource(R.string.activity_title),
                Modifier.widthIn(max = 720.dp).padding(horizontal = gutter),
            ) {
                actions()
            }
        } else {
            Row(
                modifier = Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(horizontal = gutter, vertical = 6.dp),
                horizontalArrangement = Arrangement.End,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                actions()
            }
        }
        LazyColumn(Modifier.widthIn(max = 720.dp).weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(start = gutter, end = gutter, bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            item {
                OutlinedTextField(
                    value = searchDraft, onValueChange = { searchDraft = it },
                    modifier = Modifier.fillMaxWidth(), singleLine = true,
                    placeholder = { Text(stringResource(R.string.activity_search_title), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    leadingIcon = { Icon(painterResource(R.drawable.nola_search), null, Modifier.size(18.dp)) },
                    trailingIcon = if (searchDraft.isNotEmpty()) { {
                        IconButton(onClick = { searchDraft = ""; search = "" }) {
                            Icon(Icons.Filled.Close, stringResource(R.string.notifications_clear_search))
                        }
                    } } else null,
                    shape = CircleShape,
                    colors = OutlinedTextFieldDefaults.colors(
                        unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                        focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                        unfocusedBorderColor = NolaColors.hairlineBorder,
                        focusedBorderColor = MaterialTheme.colorScheme.primary,
                    ),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { submitSearch() }),
                )
            }
            item {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .nolaGlassSurface(radius = 999.dp, strong = false)
                        .padding(4.dp),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val tabs = listOf(
                        Triple("all", R.string.activity_all, 0),
                        Triple("attention", R.string.activity_tab_attention, attentionEntries.size),
                        Triple("background", R.string.activity_tab_background, 0),
                    )
                    tabs.forEach { (tabId, labelRes, badgeCount) ->
                        val isSelected = selectedTab == tabId
                        val pillBg = if (isSelected) {
                            if (isDark) Color.White.copy(alpha = 0.14f) else Color.White.copy(alpha = 0.94f)
                        } else Color.Transparent
                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = 36.dp)
                                .clip(CircleShape)
                                .background(pillBg, CircleShape)
                                .clickable { selectedTab = tabId }
                                .padding(horizontal = 8.dp, vertical = 6.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = stringResource(labelRes),
                                    style = MaterialTheme.typography.labelLarge.copy(
                                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                                    ),
                                    color = if (isSelected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                if (badgeCount > 0) {
                                    Text(
                                        text = badgeCount.toString(),
                                        style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                                        color = NolaColors.warning,
                                        modifier = Modifier
                                            .background(NolaColors.warning.copy(alpha = 0.18f), CircleShape)
                                            .padding(horizontal = 6.dp, vertical = 1.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            }
            if (state.hasLoaded && !state.loading && !state.failed && state.entries.isEmpty() && visiblePersonalItems.isEmpty()) item {
                val filtered = selectedTab != "all" || search.isNotBlank()
                NolaEmptyState(
                    icon = if (filtered) Icons.Filled.Search else Icons.Filled.History,
                    title = stringResource(if (filtered) R.string.activity_empty_filter else R.string.activity_empty),
                    action = if (filtered) { {
                        TextButton(onClick = { searchDraft = ""; search = ""; selectedTab = "all" }) {
                            Text(stringResource(R.string.notifications_reset_filters))
                        }
                    } } else null,
                )
            }
            if (attentionEntries.isNotEmpty()) {
                item(key = "sec_attention") {
                    ActivitySectionHeader(
                        title = stringResource(R.string.activity_section_attention),
                        dotColor = NolaColors.warning,
                    )
                }
                items(attentionEntries, key = { "att_${it.run_id}" }) { entry ->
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
            if (visiblePersonalItems.isNotEmpty()) {
                item(key = "sec_personal") {
                    ActivitySectionHeader(
                        title = stringResource(R.string.activity_section_personal),
                        dotColor = Color(0xFFEC4899),
                    )
                }
                items(visiblePersonalItems, key = { "per_${it.id}" }) { item ->
                    ActivityPersonalGlassCard(item = item, isDark = isDark)
                }
            }
            if (runningEntries.isNotEmpty()) {
                item(key = "sec_running") {
                    ActivitySectionHeader(
                        title = stringResource(R.string.activity_section_running),
                        dotColor = MaterialTheme.colorScheme.primary,
                    )
                }
                items(runningEntries, key = { "run_${it.run_id}" }) { entry ->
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
            if (outcomeEntries.isNotEmpty()) {
                item(key = "sec_outcome") {
                    ActivitySectionHeader(
                        title = stringResource(R.string.activity_section_outcomes),
                        dotColor = NolaColors.success,
                    )
                }
                items(outcomeEntries, key = { "out_${it.run_id}" }) { entry ->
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
            if (state.failed) item {
                Text(stringResource(R.string.activity_read_failed), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = viewModel::retry) { Text(stringResource(R.string.common_retry)) }
            }
            if (state.loading || (!state.hasLoaded && !state.failed)) item { CircularProgressIndicator(Modifier.size(24.dp)) }
            if (state.cursor != null && !state.loading && !state.failed) item {
                TextButton(onClick = viewModel::loadMore) { Text(stringResource(R.string.activity_load_more)) }
            }
        }
    }
    detail?.let { selected ->
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        val reduceMotion = rememberReduceMotionEnabled()
        var showTechnicalDetails by remember(selected.entry.run_id) { mutableStateOf(false) }
        ModalBottomSheet(
            onDismissRequest = viewModel::closeDetail,
            containerColor = com.nola.ui.components.NolaDialogTokens.containerColor,
            tonalElevation = 0.dp,
            shape = com.nola.ui.components.NolaDialogTokens.sheetShape,
            sheetState = sheetState,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .fillMaxHeight(0.88f)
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
                        .weight(1f)
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    if (selected.loading) {
                        CircularProgressIndicator(Modifier.size(24.dp))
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
                        Text(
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
                            enter = nolaDisclosureEnter(reduceMotion),
                            exit = nolaDisclosureExit(reduceMotion),
                        ) {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(stringResource(R.string.activity_execution_boundary), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                Text(stringResource(R.string.activity_execution_host), style = MaterialTheme.typography.labelMedium)
                                Text(value.execution_host_id ?: stringResource(R.string.activity_host_unknown), style = MaterialTheme.typography.bodySmall)
                                Text(stringResource(R.string.activity_context_scope), style = MaterialTheme.typography.labelMedium)
                                Text(
                                    stringResource(when (value.context_scope) {
                                        "task" -> R.string.activity_context_task
                                        "conversation" -> R.string.activity_context_conversation
                                        else -> R.string.activity_context_unavailable
                                    }),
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
                            text = stringResource(R.string.activity_open_source),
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
    "answered", "completed", "action_completed" -> NolaColors.success
    "running" -> MaterialTheme.colorScheme.primary
    "waiting_input", "blocked", "incomplete" -> NolaColors.warning
    "failed" -> MaterialTheme.colorScheme.error
    else -> MaterialTheme.colorScheme.onSurfaceVariant
}

private fun activitySource(source: String): Int = when (source) {
    "agent" -> R.string.activity_agent
    "automation" -> R.string.activity_plan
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

@Composable
private fun ActivityPersonalGlassCard(
    item: PersonalAttentionItem,
    isDark: Boolean,
) {
    val (icon, tint) = when (item.category) {
        PersonalAttentionCategory.BIRTHDAY -> Icons.Filled.CardGiftcard to Color(0xFFEC4899)
        PersonalAttentionCategory.CALENDAR -> Icons.Filled.CalendarMonth to MaterialTheme.colorScheme.primary
        PersonalAttentionCategory.REMINDER -> Icons.Filled.Checklist to NolaColors.warning
    }
    val accentBorder = if (item.isUrgent) tint.copy(alpha = if (isDark) 0.42f else 0.34f) else Color.Unspecified
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .nolaGlassSurface(radius = 18.dp, strong = false, border = accentBorder)
            .padding(14.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Box(
            modifier = Modifier
                .size(36.dp)
                .background(tint.copy(alpha = 0.14f), RoundedCornerShape(10.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = item.title,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.titleMedium.copy(
                        fontSize = 15.5.sp,
                        lineHeight = 22.sp,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    modifier = Modifier.weight(1f),
                )
                val itemDateFormat = remember(java.util.Locale.getDefault()) {
                    DateFormat.getDateInstance(DateFormat.SHORT)
                }
                Text(
                    text = itemDateFormat.format(Date(item.timestampMs)),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (item.subtitle.isNotEmpty()) {
                Text(
                    text = item.subtitle,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodyMedium.copy(
                        fontSize = 13.5.sp,
                        lineHeight = 20.sp,
                    ),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun ActivitySectionHeader(
    title: String,
    dotColor: Color,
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
                .size(8.dp)
                .background(dotColor, CircleShape),
        )
        Text(
            text = title,
            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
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
    val sec = entry.resolvedSection()
    val isFailed = entry.status == "failed" || entry.status == "error"
    val dotColor = when {
        isFailed -> MaterialTheme.colorScheme.error
        sec == "attention" -> NolaColors.warning
        sec == "running" -> MaterialTheme.colorScheme.primary
        else -> NolaColors.success
    }
    val accentBorder = when {
        isFailed -> MaterialTheme.colorScheme.error.copy(alpha = if (isDark) 0.42f else 0.34f)
        sec == "attention" -> NolaColors.warning.copy(alpha = if (isDark) 0.40f else 0.32f)
        else -> Color.Unspecified
    }
    val rimBrush = Brush.verticalGradient(
        colors = if (isDark) {
            listOf(Color.White.copy(alpha = 0.22f), Color.White.copy(alpha = 0.05f))
        } else {
            listOf(Color.White.copy(alpha = 0.90f), Color.Black.copy(alpha = 0.07f))
        },
    )
    val cardShape = RoundedCornerShape(18.dp)
    val resolvedTitle = resolveActivityDisplayTitle(entry.title, entry.conversation_id, fallbackTitle)
    val summary = entry.displaySummary()
    val hasConversation = entry.conversation_id.isNotBlank()

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .nolaGlassSurface(radius = 18.dp, strong = false, border = accentBorder)
            .border(1.dp, rimBrush, cardShape)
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
            val entryDateFormat = remember(java.util.Locale.getDefault()) {
                DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)
            }
            Text(
                text = entryDateFormat.format(Date(entry.created_at_ms)),
                style = MaterialTheme.typography.labelSmall,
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
        if (!entry.backend.isNullOrBlank() || !entry.branch.isNullOrBlank() || (entry.count ?: 1) > 1) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(start = 15.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                entry.backend?.takeIf { it.isNotBlank() }?.let { backend ->
                    Text(
                        text = backend,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier
                            .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.12f), CircleShape)
                            .padding(horizontal = 8.dp, vertical = 2.dp),
                    )
                }
                entry.count?.takeIf { it > 1 }?.let { cnt ->
                    Text(
                        text = "×$cnt",
                        style = MaterialTheme.typography.labelSmall,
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
        if (sec == "running") {
            LinearProgressIndicator(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 15.dp, top = 2.dp)
                    .height(4.dp)
                    .clip(CircleShape),
                color = MaterialTheme.colorScheme.primary,
                trackColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f),
            )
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
                    val bgColor = when {
                        isPrimary -> MaterialTheme.colorScheme.primary
                        else -> MaterialTheme.colorScheme.onSurface.copy(alpha = if (isDark) 0.10f else 0.06f)
                    }
                    val fgColor = when {
                        isPrimary -> MaterialTheme.colorScheme.onPrimary
                        isDestructive -> MaterialTheme.colorScheme.error
                        else -> MaterialTheme.colorScheme.onSurface
                    }
                    val label = activityInlineActionLabel(action.id)
                    Box(
                        modifier = Modifier
                            .heightIn(min = 34.dp)
                            .clip(CircleShape)
                            .background(bgColor, CircleShape)
                            .clickable {
                                if (action.id == "open_conversation") {
                                    if (hasConversation) onOpenConversation(entry.conversation_id) else onOpenDetail()
                                } else {
                                    onExecuteAction(action)
                                }
                            }
                            .padding(horizontal = 13.dp, vertical = 7.dp),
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
        } else if (hasConversation || sec == "attention") {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
            ) {
                val isPrimaryAction = sec == "attention"
                val buttonLabel = when {
                    isFailed -> stringResource(R.string.common_retry)
                    sec == "attention" -> stringResource(R.string.activity_review_source)
                    sec == "running" -> stringResource(R.string.activity_action_view_progress)
                    else -> stringResource(R.string.activity_action_open)
                }
                val bgColor = if (isPrimaryAction) {
                    if (isFailed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary
                } else {
                    MaterialTheme.colorScheme.onSurface.copy(alpha = if (isDark) 0.10f else 0.06f)
                }
                val fgColor = if (isPrimaryAction) {
                    if (isFailed) MaterialTheme.colorScheme.onError else MaterialTheme.colorScheme.onPrimary
                } else {
                    MaterialTheme.colorScheme.onSurface
                }
                Box(
                    modifier = Modifier
                        .heightIn(min = 34.dp)
                        .clip(CircleShape)
                        .background(bgColor, CircleShape)
                        .clickable {
                            if (hasConversation) onOpenConversation(entry.conversation_id)
                            else onOpenDetail()
                        }
                        .padding(horizontal = 14.dp, vertical = 7.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = buttonLabel,
                        style = MaterialTheme.typography.labelMedium.copy(
                            fontWeight = if (isPrimaryAction) FontWeight.SemiBold else FontWeight.Medium,
                        ),
                        color = fgColor,
                    )
                }
            }
        }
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

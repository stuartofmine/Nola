package com.nola.ui.screen.home

import android.text.format.DateUtils
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.animation.*
import androidx.compose.animation.core.tween
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.health.*
import com.nola.domain.model.*
import com.nola.ui.components.*
import com.nola.ui.screen.activity.ActivityScreen
import com.nola.ui.screen.activity.ActivityViewModel
import com.nola.ui.screen.intelligence.IntelligenceScreen
import com.nola.ui.screen.intelligence.IntelligenceSection
import com.nola.ui.screen.scheduled.ScheduledActionsScreen
import com.nola.ui.theme.NolaContinuousShape
import com.nola.ui.theme.nolaSurface
import java.text.DateFormat
import java.text.NumberFormat
import java.time.Instant
import java.util.Date

internal fun dataWorkspacePageTitle(page: Int): Int = when (page) {
    1 -> R.string.workspace_memory
    2 -> R.string.workspace_plans
    3 -> R.string.workspace_records
    4 -> R.string.workspace_knowledge
    else -> R.string.data_sources_screen_title
}

@Composable
internal fun DataWorkspaceScreen(
    onCreateInChat: () -> Unit = {},
    initialPage: Int = 0,
    onBack: (() -> Unit)? = null,
    onOpenConversation: (String) -> Unit = {},
    showSwitcher: Boolean = true,
    backToInformation: Boolean = false,
    activityViewModel: ActivityViewModel? = null,
) {
    var page by rememberSaveable(initialPage) { mutableIntStateOf(initialPage) }
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).testTag("data.workspace")) {
        if (onBack != null && page != 2 && page != 4) NolaTopAppBar(stringResource(dataWorkspacePageTitle(page)), onBack = onBack)
        if (showSwitcher) WorkspaceSwitcher(
            selected = page, onSelected = { page = it },
            modifier = Modifier.widthIn(max = 840.dp).fillMaxWidth().align(Alignment.CenterHorizontally).padding(horizontal = 16.dp, vertical = 10.dp),
        )
        AnimatedContent(
            targetState = page,
            transitionSpec = {
                fadeIn(tween(NolaMotion.disclosure, easing = NolaMotion.disclosureEasing)) togetherWith
                    fadeOut(tween(NolaMotion.disclosure, easing = NolaMotion.disclosureEasing))
            },
            label = "data-workspace",
            modifier = Modifier.fillMaxWidth().weight(1f),
        ) { selected ->
            val showHeaderTitle = onBack == null
            when (selected) {
                1 -> IntelligenceScreen(section = IntelligenceSection.MEMORY, showHeaderTitle = showHeaderTitle)
                2 -> ScheduledActionsScreen(onBack = onBack, onCreateInChat = onCreateInChat, onOpenConversation = onOpenConversation)
                3 -> if (activityViewModel != null) ActivityScreen(onOpenConversation = onOpenConversation, showHeaderTitle = showHeaderTitle, viewModel = activityViewModel)
                else ActivityScreen(onOpenConversation = onOpenConversation, showHeaderTitle = showHeaderTitle)
                4 -> ConversationKnowledgeScreen(onOpenConversation = onOpenConversation, onBack = onBack)
                else -> DataSourcesScreen(showHeaderTitle = showHeaderTitle)
            }
        }
    }
}

/** Mobile Information Hub: unified search + Data Sources & Connections hero + 2-col counters + single-row highlight. */
@Composable
internal fun InformationOverview(
    onOpen: (Int) -> Unit,
    onOpenHost: (() -> Unit)? = null,
    onOpenConversation: ((String) -> Unit)? = null,
    viewModel: InformationOverviewViewModel = hiltViewModel(),
    onShowActivity: (() -> Unit)? = null,
    pendingActivityCount: Int = 0,
) {
    val overview by viewModel.state.collectAsStateWithLifecycle()
    val pairing by viewModel.computerPairing.collectAsStateWithLifecycle(initialValue = null)
    val gutter = nolaPageGutter()
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var searchQuery by rememberSaveable { mutableStateOf("") }
    val normalizedQuery = searchQuery.trim()
    val isSearching = normalizedQuery.isNotEmpty()
    val untitledLabel = stringResource(R.string.conversation_untitled)

    val matchedSources = remember(overview.dataSources, normalizedQuery) {
        if (normalizedQuery.isEmpty()) emptyList()
        else overview.dataSources.filter {
            it.name.contains(normalizedQuery, ignoreCase = true) ||
                it.location.contains(normalizedQuery, ignoreCase = true)
        }
    }
    val matchedMemories = remember(overview.memories, normalizedQuery) {
        if (normalizedQuery.isEmpty()) emptyList()
        else overview.memories.filter {
            it.content.contains(normalizedQuery, ignoreCase = true) ||
                it.tags.any { tag -> tag.contains(normalizedQuery, ignoreCase = true) }
        }
    }
    val matchedKnowledge = remember(overview.knowledgeItems, normalizedQuery) {
        if (normalizedQuery.isEmpty()) emptyList()
        else overview.knowledgeItems.filter {
            it.title.contains(normalizedQuery, ignoreCase = true)
        }
    }

    LifecycleResumeEffect(Unit) { viewModel.refresh(); onPauseOrDispose { } }

    Column(
        Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .testTag("information.overview"),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        if (onShowActivity != null) com.nola.ui.screen.activity.WorkbenchHeader(
            library = true, switchSection = onShowActivity, refresh = viewModel::refresh, refreshEnabled = true,
            onOpenPlans = { onOpen(2) }, pending = pendingActivityCount,
        ) else NolaRootPageTitle(
            stringResource(R.string.tab_information),
            Modifier.widthIn(max = 720.dp).padding(horizontal = gutter),
        )
        LazyColumn(
            modifier = Modifier.widthIn(max = 720.dp).weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(start = gutter, end = gutter, top = 6.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            item(key = "info_search", contentType = "search") {
                NolaListSearch(
                    value = searchQuery,
                    placeholder = stringResource(R.string.information_search_placeholder),
                    onValueChange = { searchQuery = it },
                    onSearch = { focus.clearFocus(); keyboard?.hide() },
                    onClear = { searchQuery = "" },
                    modifier = Modifier.testTag("information.search"),
                )
            }

            if (isSearching) {
                val hasAnyMatch = matchedSources.isNotEmpty() || matchedMemories.isNotEmpty() || matchedKnowledge.isNotEmpty()
                if (!hasAnyMatch) {
                    item(key = "info_search_empty", contentType = "search_empty") {
                        NolaEmptyState(
                            icon = Icons.Filled.Search,
                            title = stringResource(R.string.information_search_empty),
                        )
                    }
                } else {
                    if (matchedSources.isNotEmpty()) {
                        item(key = "search_sec_sources", contentType = "search_header") {
                            InformationHubSectionLabel(stringResource(R.string.data_sources_screen_title))
                        }
                        item(key = "search_card_sources", contentType = "search_group") {
                            InformationGlassCard {
                                matchedSources.take(5).forEachIndexed { index, source ->
                                    InformationDataSourceRow(source = source, onClick = { onOpen(0) })
                                    if (index != matchedSources.take(5).lastIndex) {
                                        HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp, modifier = Modifier.padding(start = 24.dp))
                                    }
                                }
                            }
                        }
                    }
                    if (matchedMemories.isNotEmpty()) {
                        item(key = "search_sec_memories", contentType = "search_header") {
                            InformationHubSectionLabel(stringResource(R.string.workspace_memory))
                        }
                        item(key = "search_card_memories", contentType = "search_group") {
                            InformationGlassCard {
                                matchedMemories.take(5).forEachIndexed { index, memory ->
                                    InformationCompactTextRow(
                                        tag = stringResource(R.string.information_tag_memory),
                                        title = memory.content.lineSequence().firstOrNull { it.isNotBlank() }?.trim() ?: memory.content.trim(),
                                        timeLabel = relativeTime(Instant.ofEpochMilli(maxOf(memory.updatedAt, memory.createdAt))),
                                        onClick = { onOpen(1) },
                                    )
                                    if (index != matchedMemories.take(5).lastIndex) {
                                        HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp)
                                    }
                                }
                            }
                        }
                    }
                    if (matchedKnowledge.isNotEmpty()) {
                        item(key = "search_sec_knowledge", contentType = "search_header") {
                            InformationHubSectionLabel(stringResource(R.string.workspace_knowledge))
                        }
                        item(key = "search_card_knowledge", contentType = "search_group") {
                            InformationGlassCard {
                                matchedKnowledge.take(5).forEachIndexed { index, item ->
                                    InformationCompactTextRow(
                                        tag = stringResource(R.string.information_tag_knowledge),
                                        title = item.title.ifBlank { untitledLabel },
                                        timeLabel = relativeTime(Instant.ofEpochMilli(item.updatedAtMs)),
                                        onClick = { onOpenConversation?.invoke(item.id) ?: onOpen(4) },
                                    )
                                    if (index != matchedKnowledge.take(5).lastIndex) {
                                        HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp)
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                // Primary Hero Card: Data Sources & Connections
                item(key = "info_sources_hero", contentType = "sources_hero") {
                    InformationGlassCard {
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = 52.dp)
                                .testTag("information.category.0")
                                .clickable(role = Role.Button) { onOpen(0) }
                                .padding(vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                painterResource(R.drawable.nola_folder),
                                contentDescription = null,
                                modifier = Modifier.size(19.dp),
                                tint = MaterialTheme.colorScheme.onSurface,
                            )
                            Text(
                                text = stringResource(R.string.information_sources_and_connections),
                                style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                                color = MaterialTheme.colorScheme.onSurface,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            if (overview.connectedSourceCount > 0) Text(
                                text = stringResource(R.string.information_connected_count, overview.connectedSourceCount),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Icon(
                                Icons.AutoMirrored.Filled.KeyboardArrowRight,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }

                        HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp)

                        // Paired Host Row
                        val host = pairing?.displayName
                        val hostStatusLabel = when {
                            pairing == null -> ""
                            host == null -> stringResource(R.string.information_host_connect_hint)
                            pairing?.defaultForNewChats == true -> stringResource(R.string.host_roster_active_badge)
                            else -> stringResource(R.string.information_host_paired)
                        }
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp).testTag("information.host")
                                .clickable(role = Role.Button) { onOpenHost?.invoke() ?: onOpen(0) }
                                .padding(vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                painterResource(R.drawable.nola_host),
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(
                                    text = host ?: stringResource(if (pairing == null) R.string.models_web_host else R.string.information_host_unpaired),
                                    style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.5.sp, fontWeight = FontWeight.Medium),
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                if (hostStatusLabel.isNotEmpty()) Text(
                                    text = hostStatusLabel,
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            Icon(
                                Icons.AutoMirrored.Filled.KeyboardArrowRight,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }

                        // Real Data Sources compact single-line rows
                        val visibleSources = overview.dataSources.take(5)
                        visibleSources.forEach { source ->
                            HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp, modifier = Modifier.padding(start = 17.dp))
                            InformationDataSourceRow(source = source, onClick = { onOpen(0) })
                        }
                    }
                }

                // Compact 2-column counter cards: Long-Term Memory & Conversation Knowledge (NO detail previews)
                item(key = "info_counter_grid", contentType = "counter_grid") {
                    Row(
                        modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Min),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        InformationCounterCard(
                            iconRes = R.drawable.nola_person,
                            title = stringResource(R.string.workspace_memory),
                            count = overview.memoryCount,
                            testTag = "information.category.1",
                            onClick = { onOpen(1) },
                            modifier = Modifier.weight(1f),
                        )
                        InformationCounterCard(
                            iconRes = R.drawable.nola_file,
                            title = stringResource(R.string.workspace_knowledge),
                            count = overview.knowledgeCount,
                            testTag = "information.category.4",
                            onClick = { onOpen(4) },
                            modifier = Modifier.weight(1f),
                        )
                    }
                }

                // Single-row "Recent Highlights" (hidden when empty)
                overview.recentHighlight?.let { highlight ->
                    item(key = "info_recent_highlight", contentType = "recent_highlight") {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            InformationHubSectionLabel(stringResource(R.string.information_recent_highlights))
                            InformationGlassCard {
                                val tagLabel = when (highlight.kind) {
                                    InformationHighlightKind.MEMORY -> stringResource(R.string.information_tag_memory)
                                    InformationHighlightKind.KNOWLEDGE -> stringResource(R.string.information_tag_knowledge)
                                    InformationHighlightKind.DATA_SOURCE -> stringResource(R.string.information_tag_source)
                                }
                                InformationCompactTextRow(
                                    tag = tagLabel,
                                    title = highlight.title.ifBlank { untitledLabel },
                                    timeLabel = relativeTime(Instant.ofEpochMilli(highlight.timestampMs)),
                                    onClick = {
                                        if (highlight.conversationId != null && onOpenConversation != null) {
                                            onOpenConversation(highlight.conversationId)
                                        } else {
                                            onOpen(highlight.targetPage)
                                        }
                                    },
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
private fun InformationGlassCard(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val cardShape = NolaContinuousShape(20.dp)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(cardShape)
            .background(NolaColors.glassBrush, cardShape)
            .border(0.75.dp, NolaColors.hairlineBorder, cardShape)
            .padding(horizontal = 14.dp, vertical = 6.dp),
        content = content,
    )
}

@Composable
private fun InformationHubSectionLabel(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = 4.dp),
    )
}

@Composable
private fun InformationDataSourceRow(
    source: CustomDataSourceConfig,
    onClick: () -> Unit,
) {
    val needsAttention = source.needsAttention
    val isConnected = source.connectionState == UnifiedDataSourceConnectionState.Ready
    val dotColor = when {
        needsAttention -> NolaColors.warning
        isConnected -> NolaColors.success
        else -> NolaColors.inkMuted.copy(alpha = 0.45f)
    }
    val statusText = when {
        source.connectionState == UnifiedDataSourceConnectionState.Disabled -> stringResource(R.string.data_sources_status_disabled)
        source.connectionState == UnifiedDataSourceConnectionState.NeedsPermission -> stringResource(R.string.data_sources_status_access_needed)
        needsAttention -> stringResource(R.string.information_source_needs_attention)
        source.lastSuccessfulReadAt != null -> relativeTime(Instant.ofEpochMilli(source.lastSuccessfulReadAt))
        else -> stringResource(R.string.information_source_synced)
    }
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 46.dp)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(Modifier.size(7.dp).background(dotColor, CircleShape))
        Text(
            text = source.name,
            style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.5.sp, fontWeight = FontWeight.Medium),
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Text(
            text = statusText,
            style = MaterialTheme.typography.labelSmall,
            color = if (needsAttention) NolaColors.warning else MaterialTheme.colorScheme.onSurfaceVariant,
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

@Composable
private fun InformationCounterCard(
    iconRes: Int,
    title: String,
    count: Int,
    testTag: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val cardShape = NolaContinuousShape(20.dp)
    Column(
        modifier = modifier
            .fillMaxHeight()
            .clip(cardShape)
            .background(NolaColors.glassBrush, cardShape)
            .border(0.75.dp, NolaColors.hairlineBorder, cardShape)
            .clickable(role = Role.Button, onClick = onClick)
            .testTag(testTag)
            .padding(horizontal = 14.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.SpaceBetween,
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                painterResource(iconRes),
                contentDescription = null,
                modifier = Modifier.size(18.dp),
                tint = MaterialTheme.colorScheme.onSurface,
            )
            Text(
                text = title,
                style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.5.sp, fontWeight = FontWeight.Medium),
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.weight(1f),
            )
        }
        Spacer(Modifier.height(14.dp))
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Bottom,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = count.toString(),
                style = MaterialTheme.typography.headlineSmall.copy(
                    fontSize = 28.sp,
                    lineHeight = 32.sp,
                    fontWeight = FontWeight.SemiBold,
                    fontFeatureSettings = "tnum",
                ),
                color = MaterialTheme.colorScheme.onSurface,
            )
            Icon(
                Icons.AutoMirrored.Filled.KeyboardArrowRight,
                contentDescription = null,
                modifier = Modifier.size(18.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun InformationCompactTextRow(
    tag: String,
    title: String,
    timeLabel: String,
    onClick: () -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 46.dp)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(9.dp),
    ) {
        Text(
            text = tag,
            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            modifier = Modifier
                .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.07f), RoundedCornerShape(6.dp))
                .padding(horizontal = 7.dp, vertical = 2.dp),
        )
        Text(
            text = title,
            style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp),
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Text(
            text = timeLabel,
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

@Composable
internal fun WorkspaceSwitcher(selected: Int, onSelected: (Int) -> Unit, modifier: Modifier = Modifier) {
    val scrollState = rememberLazyListState()
    val sections = listOf(4 to R.string.workspace_knowledge, 0 to R.string.data_sources_screen_title,
        1 to R.string.workspace_memory, 2 to R.string.workspace_plans, 3 to R.string.workspace_records)
    LaunchedEffect(selected) { scrollState.animateScrollToItem(sections.indexOfFirst { it.first == selected }.coerceAtLeast(0)) }
    Surface(modifier, shape = RoundedCornerShape(999.dp), color = NolaColors.segmentTrack, border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        LazyRow(state = scrollState, modifier = Modifier.padding(3.dp)) {
            itemsIndexed(sections, key = { _, (page, _) -> page }, contentType = { _, _ -> "workspace_segment" }) { _, (page, label) ->
                WorkspaceSegment(stringResource(label), "workspace.section.$page", selected == page, { onSelected(page) })
            }
        }
    }
}

@Composable
internal fun WorkspaceSegment(title: String, testTag: String, selected: Boolean, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val haptics = rememberNolaHaptics()
    val bg by animateColorAsState(if (selected) NolaColors.segmentSelected else Color.Transparent, nolaTween(NolaMotion.fast), label = "workspace-segment-background")
    val fg by animateColorAsState(if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant, nolaTween(NolaMotion.fast), label = "workspace-segment-content")
    Surface(
        modifier = modifier.testTag(testTag).heightIn(min = 42.dp).clip(RoundedCornerShape(999.dp))
            .selectable(selected, role = Role.Tab) { if (!selected) haptics.selection(); onClick() },
        shape = RoundedCornerShape(999.dp), color = bg,
    ) {
        Box(contentAlignment = Alignment.Center) {
            Text(title, maxLines = 1, modifier = Modifier.width(IntrinsicSize.Max).padding(horizontal = 12.dp, vertical = 8.dp),
                style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, color = fg)
        }
    }
}

@Composable
internal fun DataSourcesScreen(showHeaderTitle: Boolean = true, viewModel: DataSourcesViewModel = hiltViewModel()) {
    val context = LocalContext.current
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val permissionLauncher = rememberLauncherForActivityResult(AndroidHealthDataSource.permissionContract()) { viewModel.refresh() }
    DataSourcesContent(
        state = state, showHeaderTitle = showHeaderTitle, onRefresh = viewModel::refresh,
        onRequestHealthPermission = {
            runCatching { permissionLauncher.launch(AndroidHealthDataSource.readPermissions) }
                .onFailure { viewModel.reportOperationError(context.getString(R.string.data_health_unavailable)) }
        },
        onValidateAndSave = viewModel::validateAndSave, onDelete = viewModel::delete,
        onSetEnabled = viewModel::setEnabled, onIndex = viewModel::indexSource, onClearError = viewModel::clearOperationError,
    )
}

@Composable
internal fun DataSourcesContent(
    state: DataSourcesUiState,
    onRefresh: () -> Unit,
    onRequestHealthPermission: () -> Unit,
    onValidateAndSave: (CustomDataSourceConfig, (Boolean) -> Unit) -> Unit = { _, completion -> completion(false) },
    onDelete: (String) -> Unit = {},
    onSetEnabled: (String, Boolean) -> Unit = { _, _ -> },
    onIndex: (String, (Boolean) -> Unit) -> Unit = { _, completion -> completion(false) },
    onClearError: () -> Unit = {},
    showHeaderTitle: Boolean = true,
) {
    var editingSourceId by rememberSaveable { mutableStateOf<String?>(null) }
    var showEditor by rememberSaveable { mutableStateOf(false) }
    var showValidationSuccess by rememberSaveable { mutableStateOf(false) }
    var showIndexSuccess by rememberSaveable { mutableStateOf(false) }
    val editingSource = editingSourceId?.let { id -> state.customSources.firstOrNull { it.id == id } }
    val healthState = remember(state.health, state.isRefreshing) { healthVisualState(state) }
    val readyCount = listOf(
        healthState == SourceVisualState.Ready || healthState == SourceVisualState.Partial,
        state.enabledDocumentCount > 0, state.enabledToolCount > 0 || state.enabledSkillCount > 0,
    ).count { it }
    val attentionCount = if (healthState in setOf(SourceVisualState.NeedsPermission, SourceVisualState.Error, SourceVisualState.Unavailable)) 1 else 0

    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        LazyColumn(
            modifier = Modifier.fillMaxWidth().widthIn(max = 840.dp).testTag("data.sources"),
            contentPadding = PaddingValues(start = 18.dp, end = 18.dp, top = 6.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    if (showHeaderTitle) Text(stringResource(R.string.data_sources_screen_title), style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
                    Text(stringResource(R.string.data_sources_screen_subtitle), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    @OptIn(ExperimentalLayoutApi::class)
                    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        TextButton(onClick = onRefresh, enabled = !state.isRefreshing, modifier = Modifier.heightIn(min = 48.dp)) {
                            if (state.isRefreshing) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                            else Icon(Icons.Filled.Refresh, null, Modifier.size(18.dp))
                            Spacer(Modifier.size(7.dp))
                            Text(stringResource(R.string.data_sources_action_refresh))
                        }
                        AddDataSourceButton({ onClearError(); editingSourceId = null; showEditor = true }, Modifier.testTag("data.sources.add").heightIn(min = 48.dp))
                    }
                }
            }
            if (!state.hasLoaded) {
                item(key = "source_loading") {
                    if (state.isRefreshing) {
                        Row(Modifier.fillMaxWidth().padding(vertical = 12.dp), verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                            Text(stringResource(R.string.scheduled_sources_loading))
                        }
                    } else {
                        state.operationError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                        TextButton(onRefresh) { Text(stringResource(R.string.common_retry)) }
                    }
                }
                return@LazyColumn
            }
            item {
                DataReadinessHero(
                    readyCount = readyCount + state.customSources.count { it.connectionState == UnifiedDataSourceConnectionState.Ready },
                    attentionCount = attentionCount + state.customSources.count { it.needsAttention },
                    lastReadAt = state.lastSuccessfulReadAt,
                )
            }
            item { SectionLabel(stringResource(R.string.data_sources_section_device)) }
            item {
                DataSourceCard(
                    modifier = Modifier.testTag("data.health.card"), icon = Icons.Filled.Favorite,
                    title = stringResource(R.string.data_sources_health_title), detail = healthDetail(state, healthState),
                    state = healthState, accessPolicy = DataSourceAccessPolicy.ConversationOptIn,
                    actionLabel = when (healthState) {
                        SourceVisualState.NeedsPermission -> stringResource(R.string.data_sources_action_allow)
                        SourceVisualState.Ready, SourceVisualState.Partial, SourceVisualState.Error -> stringResource(R.string.data_sources_action_refresh)
                        else -> null
                    },
                    onAction = when (healthState) {
                        SourceVisualState.NeedsPermission -> onRequestHealthPermission
                        SourceVisualState.Ready, SourceVisualState.Partial, SourceVisualState.Error -> onRefresh
                        else -> null
                    },
                )
            }
            state.operationError?.let { error -> item { DataSourceValidationErrorBanner(error, onDismiss = onClearError) } }
            if (showValidationSuccess || showIndexSuccess) {
                item {
                    Surface(
                        onClick = { showValidationSuccess = false; showIndexSuccess = false }, shape = RoundedCornerShape(20.dp),
                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f), border = BorderStroke(1.dp, NolaColors.glassBorder),
                    ) {
                        Row(Modifier.padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            Icon(Icons.Filled.Check, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                            Text(stringResource(if (showIndexSuccess) R.string.data_sources_success_indexed else R.string.data_sources_validation_success),
                                Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                            Text(stringResource(R.string.data_sources_action_dismiss), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
            }
            item { SectionLabel(stringResource(R.string.data_sources_section_readable)) }
            if (state.customSources.isEmpty()) {
                item { EmptyCustomSourcesCard { onClearError(); editingSourceId = null; showEditor = true } }
            } else {
                DataSourceAccessPolicy.entries.forEach { policy ->
                    val matching = state.customSources.filter { it.accessPolicy == policy }
                    if (matching.isNotEmpty()) {
                        item(key = "policy-${policy.name}", contentType = "policy_header") { DataSourcePolicyHeader(policy, matching.size) }
                        items(matching, key = { it.id }, contentType = { "custom_source_card" }) { source ->
                            CustomDataSourceCard(
                                source = source, validating = state.validatingSourceId == source.id,
                                indexing = state.indexingSourceId == source.id, busy = source.id in state.busySourceIds,
                                onOpen = { onClearError(); editingSourceId = source.id; showEditor = true },
                                onEnabledChange = { onSetEnabled(source.id, it) },
                                onIndex = { showIndexSuccess = false; onIndex(source.id) { if (it) showIndexSuccess = true } },
                            )
                        }
                    }
                }
                item(key = "policy_guide", contentType = "policy_guide") { DataSourcePolicyGuide() }
            }
            item(key = "section_knowledge", contentType = "section_label") { SectionLabel(stringResource(R.string.data_sources_section_knowledge)) }
            item(key = "card_documents", contentType = "summary_card") {
                DataSourceCard(
                    icon = Icons.Filled.Description, title = stringResource(R.string.data_sources_documents_title),
                    detail = if (state.enabledDocumentCount > 0) stringResource(R.string.data_sources_documents_ready_detail, state.enabledDocumentCount, NumberFormat.getIntegerInstance().format(state.documentCharacterCount))
                    else stringResource(R.string.data_sources_documents_empty_detail),
                    state = if (state.enabledDocumentCount > 0) SourceVisualState.Ready else SourceVisualState.Empty,
                )
            }
            item(key = "section_capabilities", contentType = "section_label") { SectionLabel(stringResource(R.string.data_sources_section_capabilities)) }
            item(key = "card_capabilities", contentType = "summary_card") {
                val hasCaps = state.enabledToolCount > 0 || state.enabledSkillCount > 0
                DataSourceCard(
                    icon = Icons.Filled.Storage, title = stringResource(R.string.data_sources_tools_title),
                    detail = if (hasCaps) stringResource(R.string.data_sources_tools_ready_detail, state.enabledToolCount, state.enabledSkillCount)
                    else stringResource(R.string.data_sources_tools_empty_detail),
                    state = if (hasCaps) SourceVisualState.Ready else SourceVisualState.Empty,
                )
            }
            if (state.recentUsage.isNotEmpty()) {
                item(key = "section_recent_usage", contentType = "section_label") { SectionLabel(stringResource(R.string.data_sources_section_recent_usage)) }
                items(state.recentUsage.take(8), key = { it.id }, contentType = { "usage_row" }) { DataSourceUsageRow(it) }
            }
        }
    }

    if (showEditor) {
        DataSourceEditorDialog(
            source = editingSource, validating = state.validatingSourceId != null, errorMessage = state.operationError,
            onClearError = onClearError,
            onDismiss = { onClearError(); showEditor = false; editingSourceId = null },
            onDelete = editingSource?.let { src -> { onDelete(src.id); showEditor = false; editingSourceId = null } },
            onTestAndSave = { draft -> onValidateAndSave(draft) { if (it) { showEditor = false; editingSourceId = null; showValidationSuccess = true } } },
        )
    }
}

@Composable
private fun DataSourcePolicyHeader(policy: DataSourceAccessPolicy, count: Int) {
    Row(Modifier.fillMaxWidth().testTag("data.sources.policy.${policy.name}"), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(policyLabel(policy), Modifier.weight(1f), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Surface(shape = RoundedCornerShape(999.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.62f), border = BorderStroke(1.dp, NolaColors.glassBorder)) {
            Text(count.toString(), Modifier.padding(horizontal = 8.dp, vertical = 3.dp), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun AddDataSourceButton(onClick: () -> Unit, modifier: Modifier = Modifier, iconSize: Dp = 18.dp) {
    Button(
        onClick = onClick, modifier = modifier, shape = CircleShape, contentPadding = PaddingValues(horizontal = 22.dp, vertical = 12.dp),
        colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(), elevation = nolaFlatButtonElevation(),
    ) {
        Icon(Icons.Filled.Add, null, Modifier.size(iconSize)); Spacer(Modifier.size(7.dp)); Text(stringResource(R.string.data_sources_action_add))
    }
}

@Composable
private fun DataSourceValidationErrorBanner(error: String, modifier: Modifier = Modifier, onDismiss: (() -> Unit)? = null) {
    val content: @Composable () -> Unit = {
        Column(Modifier.padding(horizontal = if (onDismiss == null) 12.dp else 14.dp, vertical = if (onDismiss == null) 10.dp else 14.dp), verticalArrangement = Arrangement.spacedBy(if (onDismiss == null) 2.dp else 4.dp)) {
            Text(stringResource(R.string.data_sources_validation_failed), style = if (onDismiss == null) MaterialTheme.typography.labelMedium else MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold, color = if (onDismiss == null) MaterialTheme.colorScheme.onErrorContainer else Color.Unspecified)
            Text(error, style = MaterialTheme.typography.bodySmall, color = if (onDismiss == null) MaterialTheme.colorScheme.onErrorContainer else Color.Unspecified)
            if (onDismiss != null) Text(stringResource(R.string.data_sources_action_dismiss), style = MaterialTheme.typography.labelSmall)
        }
    }
    val shape = RoundedCornerShape(20.dp)
    val color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.72f)
    val border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.28f))
    if (onDismiss != null) Surface(onClick = onDismiss, modifier = modifier, shape = shape, color = color, border = border, content = content)
    else Surface(modifier = modifier, shape = shape, color = color, border = border, content = content)
}

@Composable
private fun DataSourceIconTile(icon: ImageVector, tint: Color, radius: Dp = 13.dp, pad: Dp = 10.dp, iconSize: Dp? = null, alpha: Float = 0.10f) {
    Surface(shape = RoundedCornerShape(radius), color = tint.copy(alpha = alpha)) {
        Icon(icon, null, Modifier.padding(pad).let { if (iconSize != null) it.size(iconSize) else it }, tint = tint)
    }
}

@Composable
private fun EmptyCustomSourcesCard(onAdd: () -> Unit) {
    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surface, border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Column(Modifier.padding(18.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(Icons.Filled.Link, null, tint = MaterialTheme.colorScheme.primary)
            Text(stringResource(R.string.data_sources_empty_title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            Text(stringResource(R.string.data_sources_empty_detail), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            AddDataSourceButton(onAdd, Modifier.testTag("data.sources.empty.add").heightIn(min = 48.dp), iconSize = 17.dp)
        }
    }
}

@Composable
private fun DataSourcePolicyGuide() {
    var isExpanded by rememberSaveable { mutableStateOf(false) }
    Surface(onClick = { isExpanded = !isExpanded }, shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.40f), border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Column(Modifier.padding(horizontal = 15.dp, vertical = 13.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
                DataSourceIconTile(Icons.Filled.Storage, MaterialTheme.colorScheme.primary, 11.dp, 8.dp, 17.dp, 0.09f)
                Text(stringResource(R.string.data_sources_editor_policy), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                NolaDisclosureChevron(expanded = isExpanded)
            }
            AnimatedVisibility(visible = isExpanded, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    listOf(
                        Triple(Icons.Filled.Check, DataSourceAccessPolicy.DefaultEnabled, MaterialTheme.colorScheme.primary),
                        Triple(Icons.AutoMirrored.Filled.Chat, DataSourceAccessPolicy.ConversationOptIn, MaterialTheme.colorScheme.tertiary),
                        Triple(Icons.Filled.Warning, DataSourceAccessPolicy.AskWhenRelevant, MaterialTheme.colorScheme.tertiary),
                        Triple(Icons.Filled.CloudOff, DataSourceAccessPolicy.Blocked, MaterialTheme.colorScheme.error),
                    ).forEach { (icon, policy, tint) ->
                        Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
                            DataSourceIconTile(icon, tint, 11.dp, 8.dp, 17.dp, 0.09f)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(policyLabel(policy), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                                Text(policyDetail(policy), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
@OptIn(ExperimentalLayoutApi::class)
private fun CustomDataSourceCard(
    source: CustomDataSourceConfig, validating: Boolean, indexing: Boolean = false, busy: Boolean,
    onOpen: () -> Unit, onEnabledChange: (Boolean) -> Unit, onIndex: () -> Unit = {},
) {
    val state = if (validating || indexing || busy) SourceVisualState.Updating else when (source.connectionState) {
        UnifiedDataSourceConnectionState.Disabled -> SourceVisualState.Disabled
        UnifiedDataSourceConnectionState.Ready -> SourceVisualState.Ready
        UnifiedDataSourceConnectionState.NeedsPermission -> SourceVisualState.NeedsPermission
        UnifiedDataSourceConnectionState.Error -> SourceVisualState.Error
        UnifiedDataSourceConnectionState.Unavailable -> SourceVisualState.Untested
    }
    Surface(onClick = onOpen, modifier = Modifier.testTag("data.sources.source.${source.id}"), shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface, tonalElevation = 0.dp, border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(11.dp)) {
            Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                DataSourceIconTile(if (source.kind == UnifiedDataSourceKind.Imap) Icons.Filled.Mail else Icons.Filled.Link, sourceTint(state))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(source.name, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    Text(source.location, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Box(Modifier.size(width = 52.dp, height = 48.dp), contentAlignment = Alignment.Center) {
                    if (validating || busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                    else NolaSwitch(source.enabled, onEnabledChange, Modifier.semantics { contentDescription = source.name })
                }
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(7.dp)) {
                SourceStatusBadge(state)
                SourceMetadataPill(dataSourceKindDisplayLabel(source.kind))
                SourceMetadataPill(policyLabel(source.accessPolicy))
                SourceMetadataPill(
                    stringResource(if (source.allowCloudContext) R.string.data_sources_cloud_allowed else R.string.data_sources_cloud_local_only),
                    if (source.allowCloudContext) Icons.Filled.Cloud else Icons.Filled.CloudOff,
                )
            }
            source.validationContract?.let { DataSourceContractSummary(source) }
            source.lastError?.takeIf(String::isNotBlank)?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = onIndex, enabled = !validating && !indexing && !busy, modifier = Modifier.testTag("data.sources.index.${source.id}")) {
                    if (indexing) {
                        CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp); Spacer(Modifier.size(6.dp)); Text(stringResource(R.string.data_sources_status_indexing))
                    } else {
                        Icon(Icons.Filled.Refresh, null, Modifier.size(16.dp)); Spacer(Modifier.size(5.dp)); Text(stringResource(R.string.data_sources_action_index))
                    }
                }
            }
        }
    }
}

@Composable
private fun DataSourceContractSummary(source: CustomDataSourceConfig) {
    val contract = source.validationContract ?: return
    Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.36f), border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Row(Modifier.padding(horizontal = 12.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(Icons.Filled.Check, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(contract.readerDescription.takeIf(String::isNotBlank) ?: stringResource(R.string.data_sources_contract_reader),
                    style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(listOfNotNull(contract.format.takeIf(String::isNotBlank), stringResource(R.string.data_sources_records_count, contract.recordCount)).joinToString(" · "),
                    style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            source.lastSuccessfulReadAt?.let {
                Text(relativeTime(Instant.ofEpochMilli(it)), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
            }
        }
    }
}

@Composable
private fun SourceMetadataPill(text: String, icon: ImageVector? = null) {
    Surface(shape = RoundedCornerShape(999.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f), border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            icon?.let { Icon(it, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant) }
            Text(text, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun DataSourceUsageRow(record: DataSourceUsageRecord) {
    Surface(Modifier.testTag("data.sources.usage.${record.id}"), shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surface, border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Row(Modifier.padding(14.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
            Icon(if (record.disclosedToCloud) Icons.Filled.Cloud else Icons.Filled.CloudOff, null, Modifier.size(19.dp),
                tint = if (record.disclosedToCloud) MaterialTheme.colorScheme.tertiary else MaterialTheme.colorScheme.primary)
            Column(Modifier.weight(1f)) {
                Text(record.sourceTitle, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                Text(stringResource(R.string.data_sources_usage_detail, record.consumer, relativeTime(Instant.ofEpochMilli(record.usedAt))),
                    style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Text(stringResource(if (record.disclosedToCloud) R.string.data_sources_usage_cloud else R.string.data_sources_usage_local),
                style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

private data class ImapProviderPreset(val id: String, val label: String, val server: String, val mailbox: String = "INBOX")

private val IMAP_PROVIDER_PRESETS = listOf(
    ImapProviderPreset("gmail", "Gmail", "imap.gmail.com:993"),
    ImapProviderPreset("outlook", "Outlook", "outlook.office365.com:993"),
    ImapProviderPreset("icloud", "iCloud", "imap.mail.me.com:993"),
    ImapProviderPreset("qq", "QQ", "imap.qq.com:993"),
    ImapProviderPreset("163", "163", "imap.163.com:993"),
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DataSourceEditorDialog(
    source: CustomDataSourceConfig?, validating: Boolean, errorMessage: String? = null,
    onClearError: () -> Unit = {}, onDismiss: () -> Unit, onDelete: (() -> Unit)?,
    onTestAndSave: (CustomDataSourceConfig) -> Unit,
) {
    var name by rememberSaveable(source?.id) { mutableStateOf(source?.name.orEmpty()) }
    var kind by rememberSaveable(source?.id) { mutableStateOf(source?.kind ?: UnifiedDataSourceKind.Url) }
    var location by rememberSaveable(source?.id) { mutableStateOf(source?.location.orEmpty()) }
    var imapUsername by rememberSaveable(source?.id) { mutableStateOf(source?.imapUsername.orEmpty()) }
    var imapMailbox by rememberSaveable(source?.id) { mutableStateOf(source?.imapMailbox?.ifBlank { "INBOX" } ?: "INBOX") }
    var imapAppPassword by rememberSaveable(source?.id) { mutableStateOf("") }
    var policy by rememberSaveable(source?.id) { mutableStateOf(source?.accessPolicy ?: DataSourceAccessPolicy.ConversationOptIn) }
    var allowCloud by rememberSaveable(source?.id) { mutableStateOf(source?.allowCloudContext ?: false) }
    var maxAge by rememberSaveable(source?.id) { mutableStateOf((source?.maximumAgeMinutes ?: 60).toString()) }
    var showDeleteConfirmation by rememberSaveable(source?.id) { mutableStateOf(false) }
    var showDiscardConfirmation by rememberSaveable(source?.id) { mutableStateOf(false) }
    val imapValid = kind != UnifiedDataSourceKind.Imap || (imapUsername.isNotBlank() && (source != null || imapAppPassword.isNotBlank()))
    val valid = name.isNotBlank() && location.isNotBlank() && (maxAge.toIntOrNull() ?: 0) > 0 && imapValid
    val isDirty = name != source?.name.orEmpty() || kind != (source?.kind ?: UnifiedDataSourceKind.Url) || location != source?.location.orEmpty() ||
        imapUsername != source?.imapUsername.orEmpty() || imapMailbox != (source?.imapMailbox?.ifBlank { "INBOX" } ?: "INBOX") ||
        imapAppPassword.isNotEmpty() || policy != (source?.accessPolicy ?: DataSourceAccessPolicy.ConversationOptIn) ||
        allowCloud != (source?.allowCloudContext ?: false) || maxAge != (source?.maximumAgeMinutes ?: 60).toString()
    val requestDismiss = { if (!validating) { if (isDirty) showDiscardConfirmation = true else onDismiss() } }

    if (showDeleteConfirmation) {
        NolaConfirmDialog(
            stringResource(R.string.data_sources_delete_confirm_title), stringResource(R.string.data_sources_delete_confirm_message),
            stringResource(R.string.common_delete), enabled = !validating,
            onDismiss = { showDeleteConfirmation = false }, onConfirm = { showDeleteConfirmation = false; onDelete?.invoke() },
        )
    }
    if (showDiscardConfirmation) {
        NolaConfirmDialog(
            stringResource(R.string.data_sources_discard_confirm_title), stringResource(R.string.data_sources_discard_confirm_message),
            stringResource(R.string.data_sources_discard_confirm_action),
            onDismiss = { showDiscardConfirmation = false }, onConfirm = { showDiscardConfirmation = false; onDismiss() },
        )
    }

    val clearErr = { if (errorMessage != null) onClearError() }
    @Composable
    fun EditorField(
        value: String, onChange: (String) -> Unit, label: String, tag: String,
        placeholder: String? = null, supporting: String? = null,
        keyboardType: KeyboardType = KeyboardType.Text, password: Boolean = false,
    ) {
        OutlinedTextField(
            enabled = !validating, value = value, onValueChange = { onChange(it); clearErr() },
            modifier = Modifier.fillMaxWidth().testTag(tag), label = { Text(label) },
            placeholder = placeholder?.let { p -> { Text(p) } }, supportingText = supporting?.let { s -> { Text(s) } },
            visualTransformation = if (password) PasswordVisualTransformation() else VisualTransformation.None,
            keyboardOptions = KeyboardOptions(keyboardType = keyboardType), singleLine = true,
        )
    }

    val sheetState = rememberGuardedEditorSheetState(validating, isDirty) { showDiscardConfirmation = true }
    NolaModalBottomSheet(onDismissRequest = requestDismiss, modifier = Modifier.testTag("data.sources.editor"), sheetState = sheetState) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(0.9f).imePadding().navigationBarsPadding().padding(horizontal = 20.dp)) {
            Column(Modifier.fillMaxWidth().padding(bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(stringResource(if (source == null) R.string.data_sources_editor_add_title else R.string.data_sources_editor_edit_title), style = MaterialTheme.typography.titleLarge)
                Text(stringResource(R.string.data_sources_editor_subtitle), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            LazyColumn(Modifier.weight(1f).testTag("data.sources.editor.fields"), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                item { EditorField(name, { name = it }, stringResource(R.string.data_sources_editor_name), "data.sources.editor.name") }
                item {
                    EditorChipGroup(stringResource(R.string.data_sources_editor_kind)) {
                        listOf(UnifiedDataSourceKind.Url, UnifiedDataSourceKind.Rss, UnifiedDataSourceKind.Sqlite, UnifiedDataSourceKind.Git, UnifiedDataSourceKind.Imap).forEach { candidate ->
                            NolaChoiceFilterChip(kind == candidate, { kind = candidate; clearErr() }, { Text(dataSourceKindDisplayLabel(candidate)) },
                                Modifier.testTag("data.sources.editor.kind.${candidate.name}"), enabled = !validating)
                        }
                    }
                }
                if (kind == UnifiedDataSourceKind.Imap) {
                    item {
                        EditorChipGroup(stringResource(R.string.data_sources_imap_presets_label)) {
                            IMAP_PROVIDER_PRESETS.forEach { preset ->
                                NolaChoiceFilterChip(
                                    location.trim().equals(preset.server, ignoreCase = true),
                                    { if (name.isBlank()) name = preset.label; location = preset.server; imapMailbox = preset.mailbox; clearErr() },
                                    { Text(preset.label) }, Modifier.testTag("data.sources.editor.imap.preset.${preset.id}"), enabled = !validating,
                                )
                            }
                        }
                    }
                }
                item {
                    EditorField(
                        location, { location = it },
                        stringResource(if (kind == UnifiedDataSourceKind.Imap) R.string.data_sources_imap_server_label else R.string.data_sources_editor_location),
                        "data.sources.editor.location", dataSourceLocationPlaceholder(kind), dataSourceLocationHint(kind),
                        if (kind == UnifiedDataSourceKind.Url || kind == UnifiedDataSourceKind.Rss) KeyboardType.Uri else KeyboardType.Text,
                    )
                }
                if (kind == UnifiedDataSourceKind.Imap) {
                    item { EditorField(imapUsername, { imapUsername = it }, stringResource(R.string.data_sources_imap_email_label), "data.sources.editor.imap.email", "you@gmail.com", keyboardType = KeyboardType.Email) }
                    item { EditorField(imapMailbox, { imapMailbox = it }, stringResource(R.string.data_sources_imap_mailbox_label), "data.sources.editor.imap.mailbox", "INBOX") }
                    item {
                        EditorField(imapAppPassword, { imapAppPassword = it }, stringResource(R.string.data_sources_imap_password_label),
                            "data.sources.editor.imap.password", stringResource(R.string.data_sources_imap_password_placeholder),
                            stringResource(R.string.data_sources_imap_password_hint), KeyboardType.Password, password = true)
                    }
                    item {
                        Surface(Modifier.fillMaxWidth().testTag("data.sources.editor.imap.security_banner"), shape = RoundedCornerShape(12.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f), border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)) {
                            Row(Modifier.padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
                                Icon(Icons.Filled.Shield, null, Modifier.padding(top = 2.dp).size(19.dp), tint = MaterialTheme.colorScheme.primary)
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                    Text(stringResource(R.string.data_sources_imap_security_title), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                                    Text(stringResource(R.string.data_sources_imap_security_desc), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            }
                        }
                    }
                }
                item {
                    Text(stringResource(R.string.data_sources_editor_policy), style = MaterialTheme.typography.labelLarge)
                    DataSourceAccessPolicy.entries.forEach { candidate ->
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(8.dp))
                                .selectable(policy == candidate, enabled = !validating, role = Role.RadioButton) { policy = candidate; clearErr() }
                                .padding(vertical = 4.dp).testTag("data.sources.editor.policy.${candidate.name}"),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            RadioButton(policy == candidate, null, enabled = !validating, colors = nolaRadioButtonColors())
                            Column(Modifier.weight(1f)) {
                                Text(policyLabel(candidate), style = MaterialTheme.typography.bodyMedium)
                                Text(policyDetail(candidate), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
                item {
                    Row(
                        Modifier.fillMaxWidth().toggleable(allowCloud, enabled = !validating, role = Role.Switch) { allowCloud = it; clearErr() }.heightIn(min = 48.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text(stringResource(R.string.data_sources_editor_cloud), style = MaterialTheme.typography.bodyMedium)
                            Text(stringResource(R.string.data_sources_editor_cloud_hint), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        NolaSwitch(allowCloud, null, enabled = !validating)
                    }
                }
                item {
                    EditorField(maxAge, { maxAge = it.filter(Char::isDigit).take(5) }, stringResource(R.string.data_sources_editor_max_age),
                        "data.sources.editor.max_age", supporting = stringResource(R.string.data_sources_editor_max_age_hint), keyboardType = KeyboardType.Number)
                }
                source?.validationContract?.let { contract ->
                    item {
                        Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.38f), border = BorderStroke(1.dp, NolaColors.glassBorder)) {
                            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(stringResource(R.string.data_sources_editor_contract), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                                Text(contract.readerDescription, style = MaterialTheme.typography.bodySmall)
                                if (contract.schemaFields.isNotEmpty()) Text(contract.schemaFields.joinToString(" · "), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
                item { Spacer(Modifier.height(8.dp)) }
            }
            errorMessage?.takeIf { it.isNotBlank() }?.let {
                DataSourceValidationErrorBanner(it, Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 6.dp).testTag("data.sources.editor.error"))
            }
            HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            @OptIn(ExperimentalLayoutApi::class)
            FlowRow(Modifier.fillMaxWidth().padding(vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                onDelete?.let {
                    TextButton({ showDeleteConfirmation = true }, enabled = !validating, colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)) {
                        Icon(Icons.Filled.Delete, null, Modifier.size(16.dp)); Spacer(Modifier.size(5.dp)); Text(stringResource(R.string.common_delete))
                    }
                }
                TextButton(requestDismiss, enabled = !validating) { Text(stringResource(R.string.common_cancel)) }
                NolaActionButton(
                    onClick = {
                        onTestAndSave((source ?: CustomDataSourceConfig(name = name, location = location)).copy(
                            name = name, location = location, kind = kind, imapUsername = imapUsername.trim(),
                            imapMailbox = imapMailbox.trim().ifBlank { "INBOX" }, imapAppPassword = imapAppPassword,
                            accessPolicy = policy, allowCloudContext = allowCloud,
                            maximumAgeMinutes = maxAge.toIntOrNull()?.coerceIn(DATA_SOURCE_MINIMUM_AGE_MINUTES, DATA_SOURCE_MAXIMUM_AGE_MINUTES) ?: 60,
                        ))
                    },
                    enabled = valid && !validating,
                    modifier = Modifier.heightIn(min = 44.dp).testTag("data.sources.editor.test_save"),
                ) {
                    if (validating) { CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp); Spacer(Modifier.size(7.dp)) }
                    Text(stringResource(R.string.data_sources_editor_test_save))
                }
            }
        }
    }
}

@Composable
private fun EditorChipGroup(label: String, content: @Composable () -> Unit) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(label, style = MaterialTheme.typography.labelLarge)
        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) { content() }
    }
}

@Composable
private fun dataSourceKindDisplayLabel(kind: UnifiedDataSourceKind): String = when (kind) {
    UnifiedDataSourceKind.Url, UnifiedDataSourceKind.Api -> "HTTP / HTTPS"
    UnifiedDataSourceKind.Rss -> stringResource(R.string.data_sources_kind_rss)
    UnifiedDataSourceKind.Sqlite -> stringResource(R.string.data_sources_kind_sqlite)
    UnifiedDataSourceKind.Git -> stringResource(R.string.data_sources_kind_git)
    UnifiedDataSourceKind.Imap -> stringResource(R.string.data_sources_kind_imap)
    UnifiedDataSourceKind.File, UnifiedDataSourceKind.Folder -> stringResource(R.string.data_sources_kind_file)
    UnifiedDataSourceKind.Health -> stringResource(R.string.data_sources_kind_health)
    UnifiedDataSourceKind.Mcp -> stringResource(R.string.data_sources_kind_mcp)
    UnifiedDataSourceKind.UploadedDocument -> stringResource(R.string.data_sources_kind_document)
    UnifiedDataSourceKind.WebHost -> stringResource(R.string.data_sources_kind_host)
    else -> stringResource(R.string.data_sources_kind_external)
}

private fun dataSourceLocationPlaceholder(kind: UnifiedDataSourceKind): String = when (kind) {
    UnifiedDataSourceKind.Rss -> "https://example.com/feed.xml"
    UnifiedDataSourceKind.Sqlite -> "/path/to/database.sqlite"
    UnifiedDataSourceKind.Git -> "/path/to/repository"
    UnifiedDataSourceKind.Imap -> "imap.gmail.com:993"
    else -> "https://example.com/data.json"
}

@Composable
private fun dataSourceLocationHint(kind: UnifiedDataSourceKind): String = stringResource(when (kind) {
    UnifiedDataSourceKind.Rss -> R.string.data_sources_form_rss_hint
    UnifiedDataSourceKind.Sqlite -> R.string.data_sources_form_sqlite_hint
    UnifiedDataSourceKind.Git -> R.string.data_sources_form_git_hint
    UnifiedDataSourceKind.Imap -> R.string.data_sources_form_imap_hint
    else -> R.string.data_sources_editor_location_hint
})

@Composable
private fun policyLabel(policy: DataSourceAccessPolicy): String = stringResource(when (policy) {
    DataSourceAccessPolicy.DefaultEnabled -> R.string.data_sources_policy_default
    DataSourceAccessPolicy.ConversationOptIn -> R.string.data_sources_policy_conversation
    DataSourceAccessPolicy.AskWhenRelevant -> R.string.data_sources_policy_ask
    DataSourceAccessPolicy.Blocked -> R.string.data_sources_policy_blocked
})

@Composable
private fun policyDetail(policy: DataSourceAccessPolicy): String = stringResource(when (policy) {
    DataSourceAccessPolicy.DefaultEnabled -> R.string.data_sources_policy_default_detail
    DataSourceAccessPolicy.ConversationOptIn -> R.string.data_sources_policy_conversation_detail
    DataSourceAccessPolicy.AskWhenRelevant -> R.string.data_sources_policy_ask_detail
    DataSourceAccessPolicy.Blocked -> R.string.data_sources_policy_blocked_detail
})

internal enum class SourceVisualState { Ready, Partial, NeedsPermission, Updating, Disabled, Empty, Error, Unavailable, Untested }

internal fun healthVisualState(state: DataSourcesUiState): SourceVisualState {
    val health = state.health ?: return SourceVisualState.Updating
    return when {
        state.isRefreshing && health.updatedAt == null -> SourceVisualState.Updating
        health.error != null -> SourceVisualState.Error
        health.availability != AndroidHealthAvailability.Available -> SourceVisualState.Unavailable
        health.permissionState != AndroidHealthPermissionState.Granted -> SourceVisualState.NeedsPermission
        health.missingPermissionCount > 0 -> SourceVisualState.Partial
        else -> SourceVisualState.Ready
    }
}

@Composable
private fun healthDetail(state: DataSourcesUiState, visualState: SourceVisualState): String {
    val health = state.health
    return when (visualState) {
        SourceVisualState.Ready -> stringResource(R.string.data_sources_health_ready_detail, health?.updatedAt?.let(::relativeTime).orEmpty())
        SourceVisualState.Partial -> stringResource(R.string.data_sources_health_partial_detail, health?.missingPermissionCount ?: 0, health?.updatedAt?.let(::relativeTime).orEmpty())
        SourceVisualState.NeedsPermission -> stringResource(R.string.data_sources_health_permission_detail)
        SourceVisualState.Updating -> stringResource(R.string.data_sources_runtime_updating_detail)
        SourceVisualState.Disabled -> stringResource(R.string.data_sources_status_disabled)
        SourceVisualState.Error -> stringResource(R.string.data_sources_health_error_detail)
        SourceVisualState.Unavailable -> stringResource(if (health?.availability == AndroidHealthAvailability.ProviderUpdateRequired) R.string.data_health_update_required else R.string.data_sources_health_unavailable_detail)
        SourceVisualState.Empty -> stringResource(R.string.data_sources_documents_empty_detail)
        SourceVisualState.Untested -> stringResource(R.string.data_sources_status_not_tested)
    }
}

@Composable
private fun DataReadinessHero(readyCount: Int, attentionCount: Int, lastReadAt: Instant?) {
    Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceVariant, border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                DataSourceIconTile(Icons.Filled.Storage, MaterialTheme.colorScheme.primary, 14.dp, 11.dp, alpha = 0.11f)
                Column {
                    Text(stringResource(R.string.data_sources_readiness_title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                    Text(stringResource(R.string.data_sources_readiness_body), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            Surface(shape = RoundedCornerShape(14.dp), color = MaterialTheme.colorScheme.surface.copy(alpha = if (NolaColors.isDark) 0.55f else 0.72f), modifier = Modifier.fillMaxWidth()) {
                Row(Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 10.dp), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    listOf(
                        Triple(stringResource(R.string.data_sources_metric_ready), readyCount.toString(), NolaColors.success),
                        Triple(stringResource(R.string.data_sources_metric_attention), attentionCount.toString(), if (attentionCount > 0) NolaColors.warning else MaterialTheme.colorScheme.onSurfaceVariant),
                        Triple(stringResource(R.string.data_sources_metric_last_read), lastReadAt?.let(::relativeTime) ?: stringResource(R.string.data_sources_never_read), MaterialTheme.colorScheme.onSurfaceVariant),
                    ).forEachIndexed { idx, (label, value, tint) ->
                        if (idx > 0) Box(Modifier.width(1.dp).height(28.dp).background(NolaColors.hairlineBorder))
                        ReadinessMetric(label, value, tint, Modifier.weight(1f))
                    }
                }
            }
        }
    }
}

@Composable
private fun ReadinessMetric(label: String, value: String, tint: Color, modifier: Modifier = Modifier) {
    Column(modifier.padding(horizontal = 4.dp, vertical = 2.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(value, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(label, style = MaterialTheme.typography.labelSmall, color = tint, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(text, Modifier.padding(top = 4.dp, start = 2.dp), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, fontWeight = FontWeight.SemiBold)
}

@Composable
@OptIn(ExperimentalLayoutApi::class)
private fun DataSourceCard(
    modifier: Modifier = Modifier, icon: ImageVector, title: String, detail: String, state: SourceVisualState,
    accessPolicy: DataSourceAccessPolicy? = null, actionLabel: String? = null, onAction: (() -> Unit)? = null,
) {
    Surface(modifier, shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surface, tonalElevation = 0.dp, border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                DataSourceIconTile(icon, sourceTint(state))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                    Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                val stackAction = actionLabel != null && onAction != null && (maxWidth < 300.dp || LocalDensity.current.fontScale >= 1.3f)
                val badges: @Composable (Modifier) -> Unit = { mod ->
                    FlowRow(mod, horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        SourceStatusBadge(state); accessPolicy?.let { SourceMetadataPill(policyLabel(it)) }
                    }
                }
                val actionBtn: @Composable (Modifier) -> Unit = { mod ->
                    OutlinedButton(onClick = onAction!!, modifier = mod.heightIn(min = 36.dp), shape = CircleShape,
                        border = BorderStroke(1.dp, NolaColors.glassBorder), contentPadding = PaddingValues(horizontal = 14.dp, vertical = 6.dp)) {
                        if (state == SourceVisualState.Updating) { CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp); Spacer(Modifier.size(6.dp)) }
                        Text(actionLabel!!, style = if (stackAction) MaterialTheme.typography.labelMedium else LocalTextStyle.current, maxLines = 1, softWrap = false)
                    }
                }
                if (stackAction) Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) { badges(Modifier.fillMaxWidth()); actionBtn(Modifier.align(Alignment.End)) }
                else Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    badges(Modifier.weight(1f)); if (actionLabel != null && onAction != null) actionBtn(Modifier)
                }
            }
        }
    }
}

@Composable
private fun SourceStatusBadge(state: SourceVisualState) {
    val label = stringResource(when (state) {
        SourceVisualState.Ready -> R.string.data_sources_status_ready
        SourceVisualState.Partial -> R.string.data_sources_status_partial
        SourceVisualState.NeedsPermission -> R.string.data_sources_status_access_needed
        SourceVisualState.Updating -> R.string.data_sources_status_updating
        SourceVisualState.Disabled -> R.string.data_sources_status_disabled
        SourceVisualState.Empty -> R.string.data_sources_status_not_configured
        SourceVisualState.Error -> R.string.data_sources_status_error
        SourceVisualState.Unavailable -> R.string.data_sources_status_unavailable
        SourceVisualState.Untested -> R.string.data_sources_status_not_tested
    })
    val icon = when (state) { SourceVisualState.Ready -> Icons.Filled.Check; SourceVisualState.Updating -> Icons.Filled.Refresh; else -> Icons.Filled.Warning }
    val tint = sourceTint(state)
    Surface(shape = RoundedCornerShape(999.dp), color = tint.copy(alpha = 0.09f), border = BorderStroke(1.dp, tint.copy(alpha = 0.24f))) {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 5.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            Icon(icon, null, Modifier.size(12.dp), tint = tint)
            Text(label, style = MaterialTheme.typography.labelSmall, color = tint, maxLines = 1, softWrap = false)
        }
    }
}

@Composable
private fun sourceTint(state: SourceVisualState): Color = when (state) {
    SourceVisualState.Ready -> MaterialTheme.colorScheme.primary
    SourceVisualState.Partial, SourceVisualState.NeedsPermission -> MaterialTheme.colorScheme.tertiary
    SourceVisualState.Updating -> MaterialTheme.colorScheme.secondary
    SourceVisualState.Error -> MaterialTheme.colorScheme.error
    SourceVisualState.Disabled, SourceVisualState.Empty, SourceVisualState.Unavailable, SourceVisualState.Untested -> MaterialTheme.colorScheme.onSurfaceVariant
}

private fun relativeTime(instant: Instant): String = DateUtils.getRelativeTimeSpanString(
    instant.toEpochMilli(), System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_RELATIVE,
).toString()

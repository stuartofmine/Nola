package com.nola.ui.screen.home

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
import com.nola.data.local.OnCoreChange
import com.nola.domain.model.*
import com.nola.ui.components.*
import com.nola.ui.screen.activity.ActivityScreen
import com.nola.ui.screen.activity.ActivityViewModel
import com.nola.ui.screen.intelligence.IntelligenceScreen
import com.nola.ui.screen.intelligence.IntelligenceSection
import com.nola.ui.screen.scheduled.ScheduledActionsScreen
import com.nola.ui.theme.NolaConcepts
import com.nola.ui.theme.NolaContinuousShape
import com.nola.ui.theme.NolaIcons
import com.nola.ui.theme.nolaSurface
import java.text.DateFormat
import java.text.NumberFormat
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
    OnCoreChange("data_sources", "memory", "conversations") { viewModel.refresh() }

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
                            icon = NolaIcons.Search,
                            title = stringResource(R.string.information_search_empty),
                        )
                    }
                } else {
                    if (matchedSources.isNotEmpty()) {
                        item(key = "search_card_sources", contentType = "search_group") {
                            NolaGroup(stringResource(R.string.data_sources_screen_title)) {
                                matchedSources.take(5).forEachIndexed { index, source ->
                                    InformationDataSourceRow(source = source, onClick = { onOpen(0) })
                                    if (index != matchedSources.take(5).lastIndex) {
                                        NolaGroupDivider()
                                    }
                                }
                            }
                        }
                    }
                    if (matchedMemories.isNotEmpty()) {
                        item(key = "search_card_memories", contentType = "search_group") {
                            NolaGroup(stringResource(R.string.workspace_memory)) {
                                matchedMemories.take(5).forEachIndexed { index, memory ->
                                    InformationCompactTextRow(
                                        tag = stringResource(R.string.information_tag_memory),
                                        title = memory.content.lineSequence().firstOrNull { it.isNotBlank() }?.trim() ?: memory.content.trim(),
                                        timeLabel = nolaRelativeTime(maxOf(memory.updatedAt, memory.createdAt)),
                                        onClick = { onOpen(1) },
                                    )
                                    if (index != matchedMemories.take(5).lastIndex) {
                                        NolaGroupDivider()
                                    }
                                }
                            }
                        }
                    }
                    if (matchedKnowledge.isNotEmpty()) {
                        item(key = "search_card_knowledge", contentType = "search_group") {
                            NolaGroup(stringResource(R.string.workspace_knowledge)) {
                                matchedKnowledge.take(5).forEachIndexed { index, item ->
                                    InformationCompactTextRow(
                                        tag = stringResource(R.string.information_tag_knowledge),
                                        title = item.title.ifBlank { untitledLabel },
                                        timeLabel = nolaRelativeTime(item.updatedAtMs),
                                        onClick = { onOpenConversation?.invoke(item.id) ?: onOpen(4) },
                                    )
                                    if (index != matchedKnowledge.take(5).lastIndex) {
                                        NolaGroupDivider()
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                item(key = "info_sources_hero", contentType = "sources_hero") {
                    NolaGroup {
                        NolaValueRow(
                            stringResource(R.string.information_sources_and_connections),
                            if (overview.connectedSourceCount > 0) stringResource(R.string.information_connected_count, overview.connectedSourceCount) else "",
                            { onOpen(0) }, Modifier.testTag("information.category.0"), icon = NolaConcepts.Sources, opensPage = true,
                        )
                        overview.dataSources.take(5).forEach { source ->
                            NolaGroupDivider(inset = INFORMATION_TEXT_INSET)
                            InformationDataSourceRow(source = source, onClick = { onOpen(0) }, inset = INFORMATION_TEXT_INSET)
                        }
                        val host = pairing?.displayName
                        NolaGroupDivider(inset = INFORMATION_TEXT_INSET)
                        NolaValueRow(
                            host ?: stringResource(if (pairing == null) R.string.models_web_host else R.string.information_host_unpaired),
                            when {
                                pairing == null -> ""
                                host == null -> stringResource(R.string.information_host_connect_hint)
                                pairing?.defaultForNewChats == true -> stringResource(R.string.host_roster_active_badge)
                                else -> stringResource(R.string.information_host_paired)
                            },
                            { onOpenHost?.invoke() ?: onOpen(0) }, Modifier.testTag("information.host"), icon = NolaConcepts.Computers, opensPage = true,
                        )
                    }
                }

                item(key = "info_counter_grid", contentType = "counter_grid") {
                    NolaGroup {
                        NolaValueRow(stringResource(R.string.workspace_memory), overview.memoryCount.toString(), { onOpen(1) },
                            Modifier.testTag("information.category.1"), icon = NolaConcepts.Memory, opensPage = true)
                        NolaGroupDivider(inset = INFORMATION_TEXT_INSET)
                        NolaValueRow(stringResource(R.string.workspace_knowledge), overview.knowledgeCount.toString(), { onOpen(4) },
                            Modifier.testTag("information.category.4"), icon = NolaConcepts.Knowledge, opensPage = true)
                    }
                }

                // Single-row "Recent Highlights" (hidden when empty)
                overview.recentHighlight?.let { highlight ->
                    item(key = "info_recent_highlight", contentType = "recent_highlight") {
                        NolaGroup(stringResource(R.string.information_recent_highlights)) {
                            val tagLabel = when (highlight.kind) {
                                InformationHighlightKind.MEMORY -> stringResource(R.string.information_tag_memory)
                                InformationHighlightKind.KNOWLEDGE -> stringResource(R.string.information_tag_knowledge)
                                InformationHighlightKind.DATA_SOURCE -> stringResource(R.string.information_tag_source)
                            }
                            InformationCompactTextRow(
                                tag = tagLabel,
                                title = highlight.title.ifBlank { untitledLabel },
                                timeLabel = nolaRelativeTime(highlight.timestampMs),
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

/** Where the text of a row with a 20 dp icon starts. */
private val INFORMATION_TEXT_INSET = 48.dp

@Composable
private fun InformationDataSourceRow(
    source: CustomDataSourceConfig,
    onClick: () -> Unit,
    inset: Dp = NolaSpacing.lg,
) {
    val needsAttention = source.needsAttention
    val isConnected = source.connectionState == UnifiedDataSourceConnectionState.Ready
    val dotColor = when {
        needsAttention -> NolaColors.warning
        isConnected -> NolaColors.success
        else -> NolaColors.inkMuted.copy(alpha = 0.45f)
    }
    val statusText = when {
        isConnected && source.lastSuccessfulReadAt != null -> nolaRelativeTime(source.lastSuccessfulReadAt)
        else -> sourceStatusLabel(source.visualState)
    }
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick)
            .heightIn(min = NolaSize.rowCompact)
            .padding(start = inset, end = NolaSpacing.lg, top = NolaSpacing.sm, bottom = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(Modifier.size(7.dp).background(dotColor, CircleShape))
        Text(
            text = source.name,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Text(
            text = statusText,
            style = MaterialTheme.typography.bodySmall,
            color = if (needsAttention) NolaColors.warning else MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
        )
        Icon(
            NolaIcons.Chevron,
            contentDescription = null,
            modifier = Modifier.size(14.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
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
            .clickable(role = Role.Button, onClick = onClick)
            .heightIn(min = NolaSize.rowCompact)
            .padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(9.dp),
    ) {
        Text(
            text = tag,
            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            modifier = Modifier
                .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.07f), RoundedCornerShape(NolaRadius.xs))
                .padding(horizontal = 7.dp, vertical = 2.dp),
        )
        Text(
            text = title,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Text(
            text = timeLabel,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
        )
        Icon(
            NolaIcons.Chevron,
            contentDescription = null,
            modifier = Modifier.size(14.dp),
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
    Surface(modifier, shape = RoundedCornerShape(NolaRadius.pill), color = NolaColors.segmentTrack, border = BorderStroke(1.dp, NolaColors.glassBorder)) {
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
        modifier = modifier.testTag(testTag).heightIn(min = 42.dp).clip(RoundedCornerShape(NolaRadius.pill))
            .selectable(selected, role = Role.Tab) { if (!selected) haptics.selection(); onClick() },
        shape = RoundedCornerShape(NolaRadius.pill), color = bg,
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
    OnCoreChange("data_sources") { viewModel.reload() }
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
    val addSource = { onClearError(); editingSourceId = null; showEditor = true }

    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        LazyColumn(
            modifier = Modifier.fillMaxWidth().widthIn(max = 840.dp).testTag("data.sources"),
            contentPadding = PaddingValues(start = nolaPageGutter(), end = nolaPageGutter(), top = 6.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.xl),
        ) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    if (showHeaderTitle) Text(stringResource(R.string.data_sources_screen_title), style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(stringResource(R.string.data_sources_screen_subtitle), Modifier.weight(1f).padding(start = NolaSpacing.xs),
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        NolaIconButton(stringResource(R.string.data_sources_action_refresh), onRefresh, enabled = !state.isRefreshing) {
                            if (state.isRefreshing) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                            else Icon(NolaIcons.Refresh, null, Modifier.size(20.dp))
                        }
                        NolaIconButton(stringResource(R.string.data_sources_action_add), addSource, Modifier.testTag("data.sources.add")) {
                            Icon(NolaIcons.Plus, null, Modifier.size(20.dp))
                        }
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
            state.operationError?.let { error -> item { DataSourceValidationErrorBanner(error, onDismiss = onClearError) } }
            if (showValidationSuccess || showIndexSuccess) {
                item {
                    Surface(
                        onClick = { showValidationSuccess = false; showIndexSuccess = false }, shape = RoundedCornerShape(NolaRadius.card),
                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f), border = BorderStroke(1.dp, NolaColors.glassBorder),
                    ) {
                        Row(Modifier.padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            Icon(NolaIcons.Check, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                            Text(stringResource(if (showIndexSuccess) R.string.data_sources_success_indexed else R.string.data_sources_validation_success),
                                Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                            Text(stringResource(R.string.data_sources_action_dismiss), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
            }
            if (state.customSources.isEmpty()) item {
                NolaGroup(stringResource(R.string.data_sources_section_readable)) {
                    NolaCompactEmptyState(NolaConcepts.Sources, stringResource(R.string.data_sources_empty_title), stringResource(R.string.data_sources_empty_detail)) {
                        NolaActionButton(addSource, Modifier.testTag("data.sources.empty.add")) { Text(stringResource(R.string.data_sources_action_add)) }
                    }
                }
            } else DataSourceAccessPolicy.entries.forEach { policy ->
                val matching = state.customSources.filter { it.accessPolicy == policy }
                if (matching.isNotEmpty()) item(key = "policy-${policy.name}", contentType = "policy") {
                    NolaGroup(policyLabel(policy), Modifier.testTag("data.sources.policy.${policy.name}")) {
                        matching.forEachIndexed { index, source ->
                            if (index > 0) NolaGroupDivider(SOURCE_ROW_INSET)
                            CustomDataSourceRow(
                                source = source, validating = state.validatingSourceId == source.id,
                                indexing = state.indexingSourceId == source.id, busy = source.id in state.busySourceIds,
                                onOpen = { onClearError(); editingSourceId = source.id; showEditor = true },
                                onEnabledChange = { onSetEnabled(source.id, it) },
                                onIndex = { showIndexSuccess = false; onIndex(source.id) { if (it) showIndexSuccess = true } },
                            )
                        }
                    }
                    Text(policyDetail(policy), Modifier.padding(start = NolaSpacing.xs, top = NolaSpacing.sm),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            item(key = "device", contentType = "device") {
                NolaGroup(stringResource(R.string.data_sources_section_device)) {
                    SourceRow(
                        NolaIcons.Heart, stringResource(R.string.data_sources_health_title), healthDetail(state, healthState), Modifier.testTag("data.health.card"),
                        detailColor = if (healthState == SourceVisualState.Error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                    ) {
                        if (healthState == SourceVisualState.NeedsPermission) TextButton(onRequestHealthPermission) { Text(stringResource(R.string.data_sources_action_allow)) }
                    }
                    NolaGroupDivider(SOURCE_ROW_INSET)
                    SourceRow(
                        NolaIcons.File, stringResource(R.string.data_sources_documents_title),
                        if (state.enabledDocumentCount > 0) stringResource(R.string.data_sources_documents_ready_detail, state.enabledDocumentCount, NumberFormat.getIntegerInstance().format(state.documentCharacterCount))
                        else stringResource(R.string.data_sources_documents_empty_detail),
                    )
                    NolaGroupDivider(SOURCE_ROW_INSET)
                    SourceRow(
                        NolaIcons.Data, stringResource(R.string.data_sources_tools_title),
                        if (state.enabledToolCount > 0 || state.enabledSkillCount > 0) stringResource(R.string.data_sources_tools_ready_detail, state.enabledToolCount, state.enabledSkillCount)
                        else stringResource(R.string.data_sources_tools_empty_detail),
                    )
                }
            }
            if (state.recentUsage.isNotEmpty()) item(key = "recent_usage", contentType = "usage") {
                NolaGroup(stringResource(R.string.data_sources_section_recent_usage)) {
                    state.recentUsage.take(8).forEachIndexed { index, record ->
                        if (index > 0) NolaGroupDivider(SOURCE_ROW_INSET)
                        SourceRow(
                            if (record.disclosedToCloud) NolaIcons.Cloud else NolaIcons.Offline, record.sourceTitle,
                            stringResource(R.string.data_sources_usage_detail, record.consumer, nolaRelativeTime(record.usedAt)),
                            Modifier.testTag("data.sources.usage.${record.id}"),
                        ) {
                            Text(stringResource(if (record.disclosedToCloud) R.string.data_sources_usage_cloud else R.string.data_sources_usage_local),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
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
private fun DataSourceValidationErrorBanner(error: String, modifier: Modifier = Modifier, onDismiss: (() -> Unit)? = null) {
    val content: @Composable () -> Unit = {
        Column(Modifier.padding(horizontal = if (onDismiss == null) 12.dp else 14.dp, vertical = if (onDismiss == null) 10.dp else 14.dp), verticalArrangement = Arrangement.spacedBy(if (onDismiss == null) 2.dp else 4.dp)) {
            Text(stringResource(R.string.data_sources_validation_failed), style = if (onDismiss == null) MaterialTheme.typography.labelMedium else MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold, color = if (onDismiss == null) MaterialTheme.colorScheme.onErrorContainer else Color.Unspecified)
            Text(error, style = MaterialTheme.typography.bodySmall, color = if (onDismiss == null) MaterialTheme.colorScheme.onErrorContainer else Color.Unspecified)
            if (onDismiss != null) Text(stringResource(R.string.data_sources_action_dismiss), style = MaterialTheme.typography.labelSmall)
        }
    }
    val shape = RoundedCornerShape(NolaRadius.card)
    val color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.72f)
    val border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.28f))
    if (onDismiss != null) Surface(onClick = onDismiss, modifier = modifier, shape = shape, color = color, border = border, content = content)
    else Surface(modifier = modifier, shape = shape, color = color, border = border, content = content)
}

/** Where the text starts after a 20 dp icon, so hairlines line up with it. */
private val SOURCE_ROW_INSET = NolaSpacing.lg + 20.dp + NolaSpacing.md

@Composable
private fun SourceRow(
    icon: ImageVector, title: String, detail: String, modifier: Modifier = Modifier,
    detailColor: Color = MaterialTheme.colorScheme.onSurfaceVariant, note: String? = null, trailing: @Composable RowScope.() -> Unit = {},
) {
    Row(
        modifier.fillMaxWidth().heightIn(min = NolaSize.rowStandard).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
    ) {
        Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurface)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(detail, style = MaterialTheme.typography.bodySmall, color = detailColor, maxLines = 3, overflow = TextOverflow.Ellipsis)
            note?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
        trailing()
    }
}

@Composable
private fun CustomDataSourceRow(
    source: CustomDataSourceConfig, validating: Boolean, indexing: Boolean, busy: Boolean,
    onOpen: () -> Unit, onEnabledChange: (Boolean) -> Unit, onIndex: () -> Unit,
) {
    val state = if (validating || indexing || busy) SourceVisualState.Updating else source.visualState
    val error = source.lastError?.takeIf { it.isNotBlank() && state == SourceVisualState.Error }
    val facts = listOfNotNull(
        if (indexing) stringResource(R.string.data_sources_status_indexing) else sourceStatusLabel(state),
        source.validationContract?.let { stringResource(R.string.data_sources_records_count, it.recordCount) },
        source.lastSuccessfulReadAt?.let { nolaRelativeTime(it) },
        stringResource(if (source.allowCloudContext) R.string.data_sources_cloud_allowed else R.string.data_sources_cloud_local_only),
    )
    var showMenu by remember { mutableStateOf(false) }
    SourceRow(
        when (source.kind) {
            UnifiedDataSourceKind.Imap -> NolaIcons.Mail
            UnifiedDataSourceKind.File, UnifiedDataSourceKind.UploadedDocument -> NolaIcons.File
            UnifiedDataSourceKind.Folder -> NolaIcons.Folder
            UnifiedDataSourceKind.Sqlite -> NolaIcons.Data
            else -> NolaIcons.Link
        },
        source.name, error ?: facts.joinToString(" · "),
        Modifier.clickable(onClick = onOpen).testTag("data.sources.source.${source.id}"),
        detailColor = if (state == SourceVisualState.Error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        note = source.location,
    ) {
        if (validating || busy || indexing) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        else NolaSwitch(source.enabled, onEnabledChange, Modifier.semantics { contentDescription = source.name })
        Box {
            IconButton({ showMenu = true }, Modifier.size(32.dp).testTag("data.sources.menu.${source.id}")) {
                Icon(NolaIcons.More, stringResource(R.string.scheduled_more_options), Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            DropdownMenu(showMenu, { showMenu = false }, shape = MaterialTheme.shapes.small, containerColor = NolaDialogTokens.containerColor) {
                DropdownMenuItem({ Text(stringResource(R.string.data_sources_action_index)) }, { showMenu = false; onIndex() },
                    Modifier.testTag("data.sources.index.${source.id}"), enabled = !validating && !indexing && !busy,
                    leadingIcon = { Icon(NolaIcons.Refresh, null, Modifier.size(18.dp)) })
                DropdownMenuItem({ Text(stringResource(R.string.data_sources_editor_edit_title)) }, { showMenu = false; onOpen() },
                    leadingIcon = { Icon(NolaIcons.Edit, null, Modifier.size(18.dp)) })
            }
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
        NolaTextField(
            enabled = !validating, value = value, onValueChange = { onChange(it); clearErr() },
            modifier = Modifier.fillMaxWidth().testTag(tag), label = { Text(label) },
            placeholder = placeholder?.let { p -> { Text(p) } }, supportingText = supporting?.let { s -> { Text(s) } },
            visualTransformation = if (password) PasswordVisualTransformation() else VisualTransformation.None,
            keyboardOptions = KeyboardOptions(keyboardType = keyboardType), singleLine = true,
        )
    }

    val sheetState = rememberGuardedEditorSheetState(validating, isDirty) { showDiscardConfirmation = true }
    NolaModalBottomSheet(onDismissRequest = requestDismiss, modifier = Modifier.testTag("data.sources.editor"), sheetState = sheetState, grouped = true) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(0.9f).imePadding().navigationBarsPadding().padding(horizontal = 20.dp)) {
            Column(Modifier.fillMaxWidth().padding(bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(stringResource(if (source == null) R.string.data_sources_editor_add_title else R.string.data_sources_editor_edit_title), style = MaterialTheme.typography.titleLarge)
                Text(stringResource(R.string.data_sources_editor_subtitle), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            LazyColumn(Modifier.weight(1f).testTag("data.sources.editor.fields"), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                item { EditorField(name, { name = it }, stringResource(R.string.data_sources_editor_name), "data.sources.editor.name") }
                item {
                    val kinds = listOf(UnifiedDataSourceKind.Url, UnifiedDataSourceKind.Rss, UnifiedDataSourceKind.Sqlite, UnifiedDataSourceKind.Git, UnifiedDataSourceKind.Imap)
                    NolaGroup {
                        NolaChoiceRow(
                            stringResource(R.string.data_sources_editor_kind), kind, kinds.map { it to dataSourceKindDisplayLabel(it) }, { kind = it; clearErr() },
                            Modifier.testTag("data.sources.editor.kind"), enabled = !validating, optionTag = { "data.sources.editor.kind.${it.name}" },
                            placeholder = dataSourceKindDisplayLabel(kind),
                        )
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
                        Surface(Modifier.fillMaxWidth().testTag("data.sources.editor.imap.security_banner"), shape = RoundedCornerShape(NolaRadius.md),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f), border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)) {
                            Row(Modifier.padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
                                Icon(NolaIcons.Shield, null, Modifier.padding(top = 2.dp).size(19.dp), tint = MaterialTheme.colorScheme.primary)
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                    Text(stringResource(R.string.data_sources_imap_security_title), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                                    Text(stringResource(R.string.data_sources_imap_security_desc), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            }
                        }
                    }
                }
                item {
                    NolaGroup {
                        NolaChoiceRow(
                            stringResource(R.string.data_sources_editor_policy), policy, DataSourceAccessPolicy.entries.map { it to policyLabel(it) }, { policy = it; clearErr() },
                            Modifier.testTag("data.sources.editor.policy"), enabled = !validating, optionTag = { "data.sources.editor.policy.${it.name}" },
                            detail = policyDetail(policy),
                        )
                        NolaGroupDivider()
                        NolaToggleRow(
                            stringResource(R.string.data_sources_editor_cloud), allowCloud, { allowCloud = it; clearErr() },
                            detail = stringResource(R.string.data_sources_editor_cloud_hint), enabled = !validating,
                        )
                    }
                }
                item {
                    EditorField(maxAge, { maxAge = it.filter(Char::isDigit).take(5) }, stringResource(R.string.data_sources_editor_max_age),
                        "data.sources.editor.max_age", supporting = stringResource(R.string.data_sources_editor_max_age_hint), keyboardType = KeyboardType.Number)
                }
                source?.validationContract?.takeIf { it.schemaFields.isNotEmpty() }?.let { contract ->
                    item {
                        NolaGroup(stringResource(R.string.data_sources_editor_contract)) {
                            Text(contract.schemaFields.joinToString(" · "), Modifier.padding(NolaSpacing.lg), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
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
                        Icon(NolaIcons.Trash, null, Modifier.size(16.dp)); Spacer(Modifier.size(5.dp)); Text(stringResource(R.string.common_delete))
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

/** What every list says about a source, so two pages never disagree on it. */
private val CustomDataSourceConfig.visualState: SourceVisualState get() = when (connectionState) {
    UnifiedDataSourceConnectionState.Disabled -> SourceVisualState.Disabled
    UnifiedDataSourceConnectionState.Ready -> SourceVisualState.Ready
    UnifiedDataSourceConnectionState.NeedsPermission -> SourceVisualState.NeedsPermission
    UnifiedDataSourceConnectionState.Error -> SourceVisualState.Error
    UnifiedDataSourceConnectionState.Unavailable -> SourceVisualState.Untested
}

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
        SourceVisualState.Ready -> stringResource(R.string.data_sources_health_ready_detail, health?.updatedAt?.let { nolaRelativeTime(it.toEpochMilli()) }.orEmpty())
        SourceVisualState.Partial -> stringResource(R.string.data_sources_health_partial_detail, health?.missingPermissionCount ?: 0, health?.updatedAt?.let { nolaRelativeTime(it.toEpochMilli()) }.orEmpty())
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
private fun sourceStatusLabel(state: SourceVisualState): String = stringResource(when (state) {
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

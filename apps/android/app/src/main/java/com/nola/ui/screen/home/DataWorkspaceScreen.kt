package com.nola.ui.screen.home

import com.nola.ui.components.dismissImeOnBlankTap
import com.nola.ui.components.NolaRootPageTitle
import com.nola.ui.theme.nolaGlassSurface
import androidx.compose.ui.graphics.luminance
import android.text.format.DateUtils
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Cloud
import androidx.compose.material.icons.filled.CloudOff
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Mail
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.filled.Lightbulb
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.CalendarMonth
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.Storage
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.foundation.selection.toggleable
import com.nola.ui.components.NolaSwitch
import com.nola.ui.components.NolaTopAppBar
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.nola.ui.components.nolaPageGutter
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.health.AndroidHealthAvailability
import com.nola.data.health.AndroidHealthDataSource
import com.nola.data.health.AndroidHealthPermissionState
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.domain.model.DataSourceAccessPolicy
import com.nola.domain.model.DataSourceUsageRecord
import com.nola.domain.model.DATA_SOURCE_MAXIMUM_AGE_MINUTES
import com.nola.domain.model.DATA_SOURCE_MINIMUM_AGE_MINUTES
import com.nola.domain.model.UnifiedDataSourceKind
import com.nola.ui.components.NolaMotion
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.theme.nolaSurface
import java.text.NumberFormat
import java.time.Instant

internal fun dataWorkspacePageTitle(page: Int): Int = when (page) {
    1 -> R.string.workspace_memory
    2 -> R.string.workspace_plans
    3 -> R.string.workspace_records
    4 -> R.string.workspace_knowledge
    else -> R.string.data_sources_screen_title
}

@Composable
fun DataWorkspaceScreen(onCreateInChat: () -> Unit = {}, initialPage: Int = 0, onBack: (() -> Unit)? = null,
    onOpenConversation: (String) -> Unit = {}, showSwitcher: Boolean = true,
    backToInformation: Boolean = false) {
    var page by rememberSaveable(initialPage) { mutableIntStateOf(initialPage) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .testTag("data.workspace")
    ) {
        // Plans and knowledge own their header actions.
        if (onBack != null && page != 2 && page != 4) {
            NolaTopAppBar(
                title = stringResource(dataWorkspacePageTitle(page)),
                onBack = onBack,
            )
        }
        if (showSwitcher) WorkspaceSwitcher(
            selected = page,
            onSelected = { page = it },
            modifier = Modifier
                .widthIn(max = 840.dp)
                .fillMaxWidth()
                .align(Alignment.CenterHorizontally)
                .padding(horizontal = 16.dp, vertical = 10.dp)
        )
        AnimatedContent(
            targetState = page,
            transitionSpec = {
                fadeIn(tween(NolaMotion.disclosure, easing = NolaMotion.disclosureEasing)) togetherWith
                    fadeOut(tween(NolaMotion.disclosure, easing = NolaMotion.disclosureEasing))
            },
            label = "data-workspace",
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f)
        ) { selected ->
            val showHeaderTitle = onBack == null
            when (selected) {
                1 -> com.nola.ui.screen.intelligence.IntelligenceScreen(
                    section = com.nola.ui.screen.intelligence.IntelligenceSection.MEMORY,
                    showHeaderTitle = showHeaderTitle,
                )
                2 -> com.nola.ui.screen.scheduled.ScheduledActionsScreen(onBack = onBack, onCreateInChat = onCreateInChat, onOpenConversation = onOpenConversation)
                3 -> com.nola.ui.screen.activity.ActivityScreen(onOpenConversation = onOpenConversation, showHeaderTitle = showHeaderTitle)
                4 -> ConversationKnowledgeScreen(onOpenConversation = onOpenConversation, onBack = onBack)
                else -> DataSourcesScreen(showHeaderTitle = showHeaderTitle)
            }
        }
    }
}

/** Mobile Information is a cohesive single-page library hub: Hero overview on top, entries below. */
@Composable
internal fun InformationOverview(
    onOpen: (Int) -> Unit,
    viewModel: InformationOverviewViewModel = androidx.hilt.navigation.compose.hiltViewModel(),
) {
    val overview by viewModel.state.collectAsStateWithLifecycle()
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val gutter = nolaPageGutter()
    val sections = remember {
        listOf(
            Triple(4, R.string.workspace_knowledge, R.string.information_knowledge_subtitle),
            Triple(1, R.string.workspace_memory, R.string.information_memory_subtitle),
            Triple(0, R.string.data_sources_screen_title, R.string.information_data_sources_subtitle),
        )
    }
    androidx.lifecycle.compose.LifecycleResumeEffect(Unit) {
        viewModel.refresh()
        onPauseOrDispose { }
    }
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .testTag("information.overview"),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        NolaRootPageTitle(
            stringResource(R.string.tab_information),
            Modifier.widthIn(max = 720.dp).padding(horizontal = gutter),
        )
        LazyColumn(
            modifier = Modifier
                .widthIn(max = 720.dp)
                .weight(1f)
                .fillMaxWidth(),
            contentPadding = androidx.compose.foundation.layout.PaddingValues(
                start = gutter,
                end = gutter,
                top = 6.dp,
                bottom = 24.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            item(key = "info_entries_card") {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .nolaGlassSurface(radius = 20.dp, strong = false),
                ) {
                    sections.forEachIndexed { index, (page, label, subtitle) ->
                        val tint = when (page) {
                            4 -> MaterialTheme.colorScheme.primary
                            1 -> Color(0xFF9333EA)
                            else -> com.nola.ui.components.NolaColors.success
                        }
                        val count = when (page) {
                            4 -> overview.knowledgeCount
                            1 -> overview.memoryCount
                            else -> overview.dataSourceCount
                        }
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 66.dp)
                                .clickable(role = Role.Button) { onOpen(page) }
                                .testTag("information.category.$page")
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(13.dp),
                        ) {
                            Box(
                                Modifier
                                    .size(38.dp)
                                    .background(tint.copy(alpha = 0.13f), RoundedCornerShape(11.dp)),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    painterResource(when (page) {
                                        4 -> R.drawable.nola_file
                                        0 -> R.drawable.nola_folder
                                        else -> R.drawable.nola_person
                                    }),
                                    contentDescription = null,
                                    modifier = Modifier.size(18.dp),
                                    tint = tint,
                                )
                            }
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = stringResource(label),
                                    style = MaterialTheme.typography.bodyMedium.copy(
                                        fontSize = 15.5.sp,
                                        lineHeight = 21.sp,
                                        fontWeight = FontWeight.SemiBold,
                                    ),
                                    color = MaterialTheme.colorScheme.onSurface,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = stringResource(subtitle),
                                    style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp),
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            Text(
                                text = count.toString(),
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier
                                    .background(
                                        MaterialTheme.colorScheme.onSurface.copy(alpha = if (isDark) 0.08f else 0.05f),
                                        CircleShape,
                                    )
                                    .padding(horizontal = 8.dp, vertical = 3.dp),
                            )
                            Icon(
                                Icons.AutoMirrored.Filled.KeyboardArrowRight,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                        if (index != sections.lastIndex) {
                            HorizontalDivider(
                                color = com.nola.ui.components.NolaColors.hairlineBorder,
                                thickness = 0.5.dp,
                                modifier = Modifier.padding(start = 67.dp),
                            )
                        }
                    }
                }
            }
            item(key = "info_hero") {
                val accentColor = MaterialTheme.colorScheme.primary
                val purpleTint = Color(0xFF9333EA)
                val attentionTint = when {
                    overview.attentionSourceCount > 0 -> com.nola.ui.components.NolaColors.warning
                    overview.totalCount == 0 -> accentColor
                    else -> com.nola.ui.components.NolaColors.success
                }
                val attentionText = when {
                    overview.attentionSourceCount > 0 -> stringResource(
                        R.string.information_hero_attention_sources,
                        overview.attentionSourceCount,
                    )
                    overview.totalCount == 0 -> stringResource(R.string.information_hero_attention_empty)
                    else -> stringResource(R.string.information_hero_attention_healthy)
                }
                val updatedLabel = overview.lastUpdatedAtMs?.let { ts ->
                    java.text.DateFormat.getDateTimeInstance(
                        java.text.DateFormat.SHORT,
                        java.text.DateFormat.SHORT,
                    ).format(java.util.Date(ts))
                } ?: stringResource(R.string.information_hero_not_synced)

                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(
                            brush = androidx.compose.ui.graphics.Brush.radialGradient(
                                colors = listOf(
                                    accentColor.copy(alpha = if (isDark) 0.18f else 0.09f),
                                    Color.Transparent,
                                ),
                            ),
                            shape = RoundedCornerShape(22.dp),
                        )
                        .nolaGlassSurface(radius = 22.dp, strong = false)
                        .padding(18.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.Top,
                    ) {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = stringResource(R.string.information_hero_total),
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Text(
                                text = overview.totalCount.toString(),
                                style = MaterialTheme.typography.displaySmall.copy(
                                    fontSize = 36.sp,
                                    lineHeight = 42.sp,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                        }
                        Row(
                            modifier = Modifier
                                .background(
                                    MaterialTheme.colorScheme.onSurface.copy(alpha = if (isDark) 0.08f else 0.05f),
                                    CircleShape,
                                )
                                .padding(horizontal = 10.dp, vertical = 6.dp),
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                painterResource(R.drawable.nola_clock),
                                contentDescription = null,
                                modifier = Modifier.size(13.dp),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Text(
                                text = updatedLabel,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                            )
                        }
                    }

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(
                                MaterialTheme.colorScheme.onSurface.copy(alpha = if (isDark) 0.05f else 0.035f),
                                RoundedCornerShape(14.dp),
                            )
                            .padding(vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        @Composable
                        fun StatCell(label: String, count: Int, dot: Color, targetPage: Int) {
                            Column(
                                modifier = Modifier
                                    .weight(1f)
                                    .clickable { onOpen(targetPage) },
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(3.dp),
                            ) {
                                Text(
                                    text = count.toString(),
                                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                                    color = MaterialTheme.colorScheme.onSurface,
                                )
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Box(Modifier.size(5.dp).background(dot, CircleShape))
                                    Text(
                                        text = label,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 1,
                                    )
                                }
                            }
                        }
                        StatCell(stringResource(R.string.information_stat_knowledge), overview.knowledgeCount, accentColor, 4)
                        Box(Modifier.width(0.75.dp).height(28.dp).background(com.nola.ui.components.NolaColors.hairlineBorder))
                        StatCell(stringResource(R.string.information_stat_memory), overview.memoryCount, purpleTint, 1)
                        Box(Modifier.width(0.75.dp).height(28.dp).background(com.nola.ui.components.NolaColors.hairlineBorder))
                        StatCell(stringResource(R.string.information_stat_sources), overview.dataSourceCount, com.nola.ui.components.NolaColors.success, 0)
                    }

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(
                                attentionTint.copy(alpha = if (isDark) 0.14f else 0.09f),
                                RoundedCornerShape(12.dp),
                            )
                            .clickable { onOpen(0) }
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(Modifier.size(8.dp).background(attentionTint, CircleShape))
                        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                text = stringResource(R.string.information_hero_attention),
                                style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                                color = attentionTint,
                            )
                            Text(
                                text = attentionText,
                                style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium),
                                color = MaterialTheme.colorScheme.onSurface,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        Icon(
                            Icons.AutoMirrored.Filled.KeyboardArrowRight,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }

        }
    }
}

@Composable
internal fun WorkspaceSwitcher(
    selected: Int,
    onSelected: (Int) -> Unit,
    modifier: Modifier = Modifier
) {
    val scrollState = rememberLazyListState()
    val sections = listOf(4 to R.string.workspace_knowledge, 0 to R.string.data_sources_screen_title,
        1 to R.string.workspace_memory, 2 to R.string.workspace_plans, 3 to R.string.workspace_records)
    LaunchedEffect(selected) { scrollState.animateScrollToItem(sections.indexOfFirst { it.first == selected }.coerceAtLeast(0)) }
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(999.dp),
        color = com.nola.ui.components.NolaColors.segmentTrack,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
    ) {
        LazyRow(state = scrollState, modifier = Modifier.padding(3.dp)) {
            itemsIndexed(sections) { _, (page, label) ->
                WorkspaceSegment(title = stringResource(label), testTag = "workspace.section.$page",
                    selected = selected == page, onClick = { onSelected(page) })
            }
        }
    }
}

@Composable
internal fun WorkspaceSegment(
    title: String,
    testTag: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier
) {
    val haptics = com.nola.ui.components.rememberNolaHaptics()
    val selectionBackground by animateColorAsState(
        targetValue = if (selected) com.nola.ui.components.NolaColors.segmentSelected else Color.Transparent,
        animationSpec = com.nola.ui.components.nolaTween(NolaMotion.fast),
        label = "workspace-segment-background"
    )
    val contentColor by animateColorAsState(
        targetValue = if (selected) {
            MaterialTheme.colorScheme.onSurface
        } else {
            MaterialTheme.colorScheme.onSurfaceVariant
        },
        animationSpec = com.nola.ui.components.nolaTween(NolaMotion.fast),
        label = "workspace-segment-content"
    )
    Surface(
        modifier = modifier
            .testTag(testTag)
            .heightIn(min = 42.dp)
            .clip(RoundedCornerShape(999.dp))
            .selectable(
                selected = selected,
                onClick = {
                    if (!selected) haptics.selection()
                    onClick()
                },
                role = Role.Tab
            ),
        shape = RoundedCornerShape(999.dp),
        color = selectionBackground
    ) {
        Box(contentAlignment = Alignment.Center) {
            Text(
                text = title,
                maxLines = 1,
                modifier = Modifier.width(IntrinsicSize.Max).padding(horizontal = 12.dp, vertical = 8.dp),
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
                color = contentColor
            )
        }
    }
}

@Composable
private fun DataSourcesScreen(
    showHeaderTitle: Boolean = true,
    viewModel: DataSourcesViewModel = hiltViewModel(),
) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val permissionLauncher = rememberLauncherForActivityResult(AndroidHealthDataSource.permissionContract()) {
        viewModel.refresh()
    }
    DataSourcesContent(
        state = state,
        showHeaderTitle = showHeaderTitle,
        onRefresh = viewModel::refresh,
        onRequestHealthPermission = {
            runCatching {
                permissionLauncher.launch(AndroidHealthDataSource.readPermissions)
            }.onFailure {
                viewModel.reportOperationError(context.getString(R.string.data_health_unavailable))
            }
        },
        onValidateAndSave = viewModel::validateAndSave,
        onDelete = viewModel::delete,
        onSetEnabled = viewModel::setEnabled,
        onIndex = viewModel::indexSource,
        onClearError = viewModel::clearOperationError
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
        state.enabledDocumentCount > 0,
        state.enabledToolCount > 0 || state.enabledSkillCount > 0
    ).count { it }
    val attentionCount = if (healthState in setOf(SourceVisualState.NeedsPermission, SourceVisualState.Error, SourceVisualState.Unavailable)) 1 else 0

    Box(
        modifier = Modifier.fillMaxSize(),
        contentAlignment = Alignment.TopCenter
    ) {
        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .widthIn(max = 840.dp)
                .testTag("data.sources"),
            contentPadding = androidx.compose.foundation.layout.PaddingValues(start = 18.dp, end = 18.dp, top = 6.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
        item {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (showHeaderTitle) {
                    Text(
                        text = stringResource(R.string.data_sources_screen_title),
                        style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.Bold
                    )
                }
                Text(
                    text = stringResource(R.string.data_sources_screen_subtitle),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                @OptIn(ExperimentalLayoutApi::class)
                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    TextButton(onClick = onRefresh, enabled = !state.isRefreshing, modifier = Modifier.heightIn(min = 48.dp)) {
                        if (state.isRefreshing) {
                            CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                        } else {
                            Icon(Icons.Filled.Refresh, contentDescription = null, modifier = Modifier.size(18.dp))
                        }
                        Spacer(Modifier.size(7.dp))
                        Text(stringResource(R.string.data_sources_action_refresh))
                    }
                    Button(
                        onClick = {
                            onClearError()
                            editingSourceId = null
                            showEditor = true
                        },
                        modifier = Modifier.testTag("data.sources.add").heightIn(min = 48.dp),
                        shape = CircleShape,
                        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 22.dp, vertical = 12.dp),
                        colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                        border = com.nola.ui.components.nolaPrimaryButtonBorder(),
                        elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    ) {
                        Icon(
                            Icons.Filled.Add,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp)
                        )
                        Spacer(Modifier.size(7.dp))
                        Text(stringResource(R.string.data_sources_action_add))
                    }
                }
            }
        }

        item {
            DataReadinessHero(
                readyCount = readyCount + state.customSources.count { it.enabled && it.isUsable },
                attentionCount = attentionCount + state.customSources.count { it.enabled && !it.isUsable },
                lastReadAt = state.lastSuccessfulReadAt
            )
        }

        item { SectionLabel(stringResource(R.string.data_sources_section_device)) }
        item {
            DataSourceCard(
                modifier = Modifier.testTag("data.health.card"),
                icon = Icons.Filled.Favorite,
                title = stringResource(R.string.data_sources_health_title),
                detail = healthDetail(state, healthState),
                state = healthState,
                accessPolicy = DataSourceAccessPolicy.ConversationOptIn,
                actionLabel = when (healthState) {
                    SourceVisualState.NeedsPermission -> stringResource(R.string.data_sources_action_allow)
                    SourceVisualState.Ready, SourceVisualState.Partial, SourceVisualState.Error -> stringResource(R.string.data_sources_action_refresh)
                    else -> null
                },
                onAction = when (healthState) {
                    SourceVisualState.NeedsPermission -> onRequestHealthPermission
                    SourceVisualState.Ready, SourceVisualState.Partial, SourceVisualState.Error -> onRefresh
                    else -> null
                }
            )
        }

        state.operationError?.let { error ->
            item {
                Surface(
                    onClick = onClearError,
                    shape = RoundedCornerShape(20.dp),
                    color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.72f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.28f)),
                ) {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(stringResource(R.string.data_sources_validation_failed), fontWeight = FontWeight.SemiBold)
                        Text(error, style = MaterialTheme.typography.bodySmall)
                        Text(stringResource(R.string.data_sources_action_dismiss), style = MaterialTheme.typography.labelSmall)
                    }
                }
            }
        }

        if (showValidationSuccess || showIndexSuccess) {
            item {
                Surface(
                    onClick = {
                        showValidationSuccess = false
                        showIndexSuccess = false
                    },
                    shape = RoundedCornerShape(20.dp),
                    color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f),
                    border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
                ) {
                    Row(
                        Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Icon(
                            Icons.Filled.Check,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                            tint = MaterialTheme.colorScheme.primary
                        )
                        Text(
                            stringResource(
                                if (showIndexSuccess) R.string.data_sources_success_indexed
                                else R.string.data_sources_validation_success
                            ),
                            modifier = Modifier.weight(1f),
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.SemiBold
                        )
                        Text(
                            stringResource(R.string.data_sources_action_dismiss),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                }
            }
        }

        item { SectionLabel(stringResource(R.string.data_sources_section_readable)) }
        if (state.customSources.isEmpty()) {
            item {
                EmptyCustomSourcesCard(
                    onAdd = {
                        onClearError()
                        editingSourceId = null
                        showEditor = true
                    }
                )
            }
        } else {
            DataSourceAccessPolicy.entries.forEach { policy ->
                val matchingSources = state.customSources.filter { it.accessPolicy == policy }
                if (matchingSources.isNotEmpty()) {
                    item(key = "policy-${policy.name}") {
                        DataSourcePolicyHeader(policy = policy, count = matchingSources.size)
                    }
                    items(matchingSources, key = { it.id }) { source ->
                        CustomDataSourceCard(
                            source = source,
                            validating = state.validatingSourceId == source.id,
                            indexing = state.indexingSourceId == source.id,
                            busy = source.id in state.busySourceIds,
                            onOpen = {
                                onClearError()
                                editingSourceId = source.id
                                showEditor = true
                            },
                            onEnabledChange = { onSetEnabled(source.id, it) },
                            onIndex = {
                                showIndexSuccess = false
                                onIndex(source.id) { success ->
                                    if (success) showIndexSuccess = true
                                }
                            }
                        )
                    }
                }
            }
            item { DataSourcePolicyGuide() }
        }

        item { SectionLabel(stringResource(R.string.data_sources_section_knowledge)) }
        item {
            DataSourceCard(
                icon = Icons.Filled.Description,
                title = stringResource(R.string.data_sources_documents_title),
                detail = if (state.enabledDocumentCount > 0) {
                    stringResource(
                        R.string.data_sources_documents_ready_detail,
                        state.enabledDocumentCount,
                        NumberFormat.getIntegerInstance().format(state.documentCharacterCount)
                    )
                } else {
                    stringResource(R.string.data_sources_documents_empty_detail)
                },
                state = if (state.enabledDocumentCount > 0) SourceVisualState.Ready else SourceVisualState.Empty
            )
        }

        item { SectionLabel(stringResource(R.string.data_sources_section_capabilities)) }
        item {
            val hasConnectedCapabilities = state.enabledToolCount > 0 || state.enabledSkillCount > 0
            DataSourceCard(
                icon = Icons.Filled.Storage,
                title = stringResource(R.string.data_sources_tools_title),
                detail = if (hasConnectedCapabilities) {
                    stringResource(
                        R.string.data_sources_tools_ready_detail,
                        state.enabledToolCount,
                        state.enabledSkillCount
                    )
                } else {
                    stringResource(R.string.data_sources_tools_empty_detail)
                },
                state = if (hasConnectedCapabilities) SourceVisualState.Ready else SourceVisualState.Empty
            )
        }

        if (state.recentUsage.isNotEmpty()) {
            item { SectionLabel(stringResource(R.string.data_sources_section_recent_usage)) }
            items(state.recentUsage.take(8), key = { it.id }) { record ->
                DataSourceUsageRow(record)
            }
        }
    }
    }


    if (showEditor) {
        DataSourceEditorDialog(
            source = editingSource,
            validating = state.validatingSourceId != null,
            errorMessage = state.operationError,
            onClearError = onClearError,
            onDismiss = {
                onClearError()
                showEditor = false
                editingSourceId = null
            },
            onDelete = editingSource?.let { source ->
                {
                    onDelete(source.id)
                    showEditor = false
                    editingSourceId = null
                }
            },
            onTestAndSave = { draft ->
                onValidateAndSave(draft) { success ->
                    if (success) {
                        showEditor = false
                        editingSourceId = null
                        showValidationSuccess = true
                    }
                }
            }
        )
    }
}

@Composable
private fun DataSourcePolicyHeader(policy: DataSourceAccessPolicy, count: Int) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("data.sources.policy.${policy.name}"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Text(
            text = policyLabel(policy),
            modifier = Modifier.weight(1f),
            style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.onSurfaceVariant
        )
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.62f),
            border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder)
        ) {
            Text(
                text = count.toString(),
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
    }
}

@Composable
private fun EmptyCustomSourcesCard(onAdd: () -> Unit) {
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
    ) {
        Column(
            Modifier.padding(18.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
            horizontalAlignment = Alignment.Start
        ) {
            Icon(Icons.Filled.Link, null, tint = MaterialTheme.colorScheme.primary)
            Text(stringResource(R.string.data_sources_empty_title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            Text(stringResource(R.string.data_sources_empty_detail), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Button(
                onClick = onAdd,
                shape = CircleShape,
                colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                border = com.nola.ui.components.nolaPrimaryButtonBorder(),
                elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 22.dp, vertical = 12.dp),
                modifier = Modifier.testTag("data.sources.empty.add").heightIn(min = 48.dp),
            ) {
                Icon(Icons.Filled.Add, null, Modifier.size(17.dp))
                Spacer(Modifier.size(7.dp))
                Text(stringResource(R.string.data_sources_action_add))
            }
        }
    }
}

@Composable
private fun DataSourcePolicyGuide() {
    var isExpanded by rememberSaveable { mutableStateOf(false) }
    val chevronRotation by animateFloatAsState(
        targetValue = if (isExpanded) 180f else 0f,
        animationSpec = tween(
            durationMillis = NolaMotion.disclosure,
            easing = NolaMotion.disclosureEasing,
        ),
        label = "data-policy-disclosure-chevron",
    )

    Surface(
        onClick = { isExpanded = !isExpanded },
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.40f),
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 15.dp, vertical = 13.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(11.dp)
            ) {
                Surface(
                    shape = RoundedCornerShape(11.dp),
                    color = MaterialTheme.colorScheme.primary.copy(alpha = 0.09f)
                ) {
                    Icon(
                        Icons.Filled.Storage,
                        contentDescription = null,
                        modifier = Modifier.padding(8.dp).size(17.dp),
                        tint = MaterialTheme.colorScheme.primary
                    )
                }
                Text(
                    stringResource(R.string.data_sources_editor_policy),
                    modifier = Modifier.weight(1f),
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.SemiBold
                )
                Icon(
                    Icons.Filled.KeyboardArrowDown,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.graphicsLayer { rotationZ = chevronRotation },
                )
            }
            AnimatedVisibility(
                visible = isExpanded,
                enter = nolaDisclosureEnter(),
                exit = nolaDisclosureExit(),
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    PolicyGuideRow(
                        icon = Icons.Filled.Check,
                        title = policyLabel(DataSourceAccessPolicy.DefaultEnabled),
                        detail = policyDetail(DataSourceAccessPolicy.DefaultEnabled),
                        tint = MaterialTheme.colorScheme.primary
                    )
                    PolicyGuideRow(
                        icon = Icons.AutoMirrored.Filled.Chat,
                        title = policyLabel(DataSourceAccessPolicy.ConversationOptIn),
                        detail = policyDetail(DataSourceAccessPolicy.ConversationOptIn),
                        tint = MaterialTheme.colorScheme.tertiary
                    )
                    PolicyGuideRow(
                        icon = Icons.Filled.Warning,
                        title = policyLabel(DataSourceAccessPolicy.AskWhenRelevant),
                        detail = policyDetail(DataSourceAccessPolicy.AskWhenRelevant),
                        tint = MaterialTheme.colorScheme.tertiary
                    )
                    PolicyGuideRow(
                        icon = Icons.Filled.CloudOff,
                        title = policyLabel(DataSourceAccessPolicy.Blocked),
                        detail = policyDetail(DataSourceAccessPolicy.Blocked),
                        tint = MaterialTheme.colorScheme.error
                    )
                }
            }
        }
    }
}

@Composable
private fun PolicyGuideRow(
    icon: ImageVector,
    title: String,
    detail: String,
    tint: Color
) {
    Row(
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(11.dp)
    ) {
        Surface(
            shape = RoundedCornerShape(11.dp),
            color = tint.copy(alpha = 0.09f)
        ) {
            Icon(
                icon,
                contentDescription = null,
                modifier = Modifier.padding(8.dp).size(17.dp),
                tint = tint
            )
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp)
        ) {
            Text(
                title,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold
            )
            Text(
                detail,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
    }
}

@Composable
@OptIn(ExperimentalLayoutApi::class)
private fun CustomDataSourceCard(
    source: CustomDataSourceConfig,
    validating: Boolean,
    indexing: Boolean = false,
    busy: Boolean,
    onOpen: () -> Unit,
    onEnabledChange: (Boolean) -> Unit,
    onIndex: () -> Unit = {}
) {
    val state = when {
        validating || indexing || busy -> SourceVisualState.Updating
        !source.enabled -> SourceVisualState.Disabled
        source.isUsable -> SourceVisualState.Ready
        source.lastError != null -> SourceVisualState.Error
        else -> SourceVisualState.Untested
    }
    Surface(
        onClick = onOpen,
        modifier = Modifier.testTag("data.sources.source.${source.id}"),
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        tonalElevation = 0.dp,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder)
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(11.dp)) {
            Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Surface(shape = RoundedCornerShape(13.dp), color = sourceTint(state).copy(alpha = 0.10f)) {
                    Icon(
                        imageVector = if (source.kind == UnifiedDataSourceKind.Imap) Icons.Filled.Mail else Icons.Filled.Link,
                        contentDescription = null,
                        modifier = Modifier.padding(10.dp),
                        tint = sourceTint(state)
                    )
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        source.name,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                    Text(source.location, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Box(
                    modifier = Modifier.size(width = 52.dp, height = 48.dp),
                    contentAlignment = Alignment.Center
                ) {
                    if (validating || busy) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(20.dp),
                            strokeWidth = 2.dp
                        )
                    } else {
                        NolaSwitch(
                            checked = source.enabled,
                            onCheckedChange = onEnabledChange,
                            modifier = Modifier.semantics { contentDescription = source.name }
                        )
                    }
                }
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(7.dp)
            ) {
                SourceStatusBadge(state)
                SourceMetadataPill(dataSourceKindDisplayLabel(source.kind))
                SourceMetadataPill(policyLabel(source.accessPolicy))
                SourceMetadataPill(
                    text = if (source.allowCloudContext) stringResource(R.string.data_sources_cloud_allowed) else stringResource(R.string.data_sources_cloud_local_only),
                    icon = if (source.allowCloudContext) Icons.Filled.Cloud else Icons.Filled.CloudOff
                )
            }
            source.validationContract?.let {
                DataSourceContractSummary(source)
            }
            source.lastError?.takeIf(String::isNotBlank)?.let { error ->
                Text(
                    error,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End
            ) {
                TextButton(
                    onClick = onIndex,
                    enabled = !validating && !indexing && !busy,
                    modifier = Modifier.testTag("data.sources.index.${source.id}")
                ) {
                    if (indexing) {
                        CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                        Spacer(Modifier.size(6.dp))
                        Text(stringResource(R.string.data_sources_status_indexing))
                    } else {
                        Icon(Icons.Filled.Refresh, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.size(5.dp))
                        Text(stringResource(R.string.data_sources_action_index))
                    }
                }
            }
        }
    }
}

@Composable
private fun DataSourceContractSummary(source: CustomDataSourceConfig) {
    val contract = source.validationContract ?: return
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.36f),
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder)
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Icon(
                Icons.Filled.Check,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.primary
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp)
            ) {
                Text(
                    text = contract.readerDescription.takeIf(String::isNotBlank)
                        ?: stringResource(R.string.data_sources_contract_reader),
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                Text(
                    text = listOfNotNull(contract.format.takeIf(String::isNotBlank),
                        stringResource(R.string.data_sources_records_count, contract.recordCount)).joinToString(" · "),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
            source.lastSuccessfulReadAt?.let {
                Text(
                    text = relativeTime(Instant.ofEpochMilli(it)),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1
                )
            }
        }
    }
}

@Composable
private fun SourceMetadataPill(text: String, icon: ImageVector? = null) {
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f),
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder)
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            icon?.let {
                Icon(it, contentDescription = null, modifier = Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Text(text, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun DataSourceUsageRow(record: DataSourceUsageRecord) {
    Surface(
        modifier = Modifier.testTag("data.sources.usage.${record.id}"),
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
    ) {
        Row(Modifier.padding(14.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
            Icon(
                if (record.disclosedToCloud) Icons.Filled.Cloud else Icons.Filled.CloudOff,
                null,
                Modifier.size(19.dp),
                tint = if (record.disclosedToCloud) MaterialTheme.colorScheme.tertiary else MaterialTheme.colorScheme.primary
            )
            Column(Modifier.weight(1f)) {
                Text(record.sourceTitle, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                Text(
                    stringResource(R.string.data_sources_usage_detail, record.consumer, relativeTime(Instant.ofEpochMilli(record.usedAt))),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
            Text(
                if (record.disclosedToCloud) stringResource(R.string.data_sources_usage_cloud) else stringResource(R.string.data_sources_usage_local),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
    }
}

private data class ImapProviderPreset(
    val id: String,
    val label: String,
    val server: String,
    val mailbox: String = "INBOX",
)

private val IMAP_PROVIDER_PRESETS = listOf(
    ImapProviderPreset(id = "gmail", label = "Gmail", server = "imap.gmail.com:993"),
    ImapProviderPreset(id = "outlook", label = "Outlook", server = "outlook.office365.com:993"),
    ImapProviderPreset(id = "icloud", label = "iCloud", server = "imap.mail.me.com:993"),
    ImapProviderPreset(id = "qq", label = "QQ", server = "imap.qq.com:993"),
    ImapProviderPreset(id = "163", label = "163", server = "imap.163.com:993"),
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DataSourceEditorDialog(
    source: CustomDataSourceConfig?,
    validating: Boolean,
    errorMessage: String? = null,
    onClearError: () -> Unit = {},
    onDismiss: () -> Unit,
    onDelete: (() -> Unit)?,
    onTestAndSave: (CustomDataSourceConfig) -> Unit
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
    val imapValid = kind != UnifiedDataSourceKind.Imap || (
        imapUsername.isNotBlank() && (source != null || imapAppPassword.isNotBlank())
    )
    val valid = name.isNotBlank() && location.isNotBlank() && (maxAge.toIntOrNull() ?: 0) > 0 && imapValid
    val isDirty = name != source?.name.orEmpty()
        || kind != (source?.kind ?: UnifiedDataSourceKind.Url)
        || location != source?.location.orEmpty()
        || imapUsername != source?.imapUsername.orEmpty()
        || imapMailbox != (source?.imapMailbox?.ifBlank { "INBOX" } ?: "INBOX")
        || imapAppPassword.isNotEmpty()
        || policy != (source?.accessPolicy ?: DataSourceAccessPolicy.ConversationOptIn)
        || allowCloud != (source?.allowCloudContext ?: false)
        || maxAge != (source?.maximumAgeMinutes ?: 60).toString()

    val requestDismiss = {
        if (!validating) {
            if (isDirty) showDiscardConfirmation = true else onDismiss()
        }
    }

    if (showDeleteConfirmation) {
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { if (!validating) showDeleteConfirmation = false },
            title = { Text(stringResource(R.string.data_sources_delete_confirm_title)) },
            text = { Text(stringResource(R.string.data_sources_delete_confirm_message)) },
            confirmButton = {
                Button(
                    onClick = {
                        showDeleteConfirmation = false
                        onDelete?.invoke()
                    },
                    enabled = !validating,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaDestructiveButtonColors(),
                    border = com.nola.ui.components.nolaDestructiveButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) {
                    Text(stringResource(R.string.common_delete))
                }
            },
            dismissButton = {
                TextButton(onClick = { showDeleteConfirmation = false }, enabled = !validating) {
                    Text(stringResource(R.string.common_cancel))
                }
            }
        )
    }

    if (showDiscardConfirmation) {
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { showDiscardConfirmation = false },
            title = { Text(stringResource(R.string.data_sources_discard_confirm_title)) },
            text = { Text(stringResource(R.string.data_sources_discard_confirm_message)) },
            confirmButton = {
                Button(
                    onClick = {
                        showDiscardConfirmation = false
                        onDismiss()
                    },
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaDestructiveButtonColors(),
                    border = com.nola.ui.components.nolaDestructiveButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) {
                    Text(stringResource(R.string.data_sources_discard_confirm_action))
                }
            },
            dismissButton = {
                TextButton(onClick = { showDiscardConfirmation = false }) {
                    Text(stringResource(R.string.common_cancel))
                }
            }
        )
    }

    val sheetState = com.nola.ui.components.rememberGuardedEditorSheetState(validating, isDirty) { showDiscardConfirmation = true }
    ModalBottomSheet(
        modifier = Modifier.dismissImeOnBlankTap().testTag("data.sources.editor"),
        onDismissRequest = requestDismiss,
        containerColor = com.nola.ui.components.NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = com.nola.ui.components.NolaDialogTokens.sheetShape,
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .fillMaxHeight(0.9f)
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp),
        ) {
            Column(
                modifier = Modifier.fillMaxWidth().padding(bottom = 12.dp),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    if (source == null) stringResource(R.string.data_sources_editor_add_title)
                    else stringResource(R.string.data_sources_editor_edit_title),
                    style = MaterialTheme.typography.titleLarge,
                )
                Text(
                    stringResource(R.string.data_sources_editor_subtitle),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            LazyColumn(
                modifier = Modifier.weight(1f).testTag("data.sources.editor.fields"),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                item {
                    OutlinedTextField(
                        value = name,
                        onValueChange = {
                            name = it
                            if (errorMessage != null) onClearError()
                        },
                        modifier = Modifier.fillMaxWidth().testTag("data.sources.editor.name"),
                        label = { Text(stringResource(R.string.data_sources_editor_name)) },
                        singleLine = true
                    )
                }
                item {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Text(
                            stringResource(R.string.data_sources_editor_kind),
                            style = MaterialTheme.typography.labelLarge
                        )
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            listOf(
                                UnifiedDataSourceKind.Url,
                                UnifiedDataSourceKind.Rss,
                                UnifiedDataSourceKind.Sqlite,
                                UnifiedDataSourceKind.Git,
                                UnifiedDataSourceKind.Imap,
                            ).forEach { candidate ->
                                val selected = kind == candidate
                                FilterChip(
                                    selected = selected,
                                    enabled = !validating,
                                    onClick = {
                                        kind = candidate
                                        if (errorMessage != null) onClearError()
                                    },
                                    shape = CircleShape,
                                    colors = com.nola.ui.components.nolaChoiceChipColors(),
                                    border = com.nola.ui.components.nolaChoiceChipBorder(enabled = !validating, selected = selected),
                                    label = { Text(dataSourceKindDisplayLabel(candidate)) },
                                    modifier = Modifier.testTag("data.sources.editor.kind.${candidate.name}")
                                )
                            }
                        }
                    }
                }
                if (kind == UnifiedDataSourceKind.Imap) {
                    item {
                        Column(
                            modifier = Modifier.fillMaxWidth(),
                            verticalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Text(
                                stringResource(R.string.data_sources_imap_presets_label),
                                style = MaterialTheme.typography.labelLarge
                            )
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .horizontalScroll(rememberScrollState()),
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                IMAP_PROVIDER_PRESETS.forEach { preset ->
                                    val selected = location.trim().equals(preset.server, ignoreCase = true)
                                    FilterChip(
                                        selected = selected,
                                        enabled = !validating,
                                        onClick = {
                                            if (name.isBlank()) {
                                                name = preset.label
                                            }
                                            location = preset.server
                                            imapMailbox = preset.mailbox
                                            if (errorMessage != null) onClearError()
                                        },
                                        shape = CircleShape,
                                        colors = com.nola.ui.components.nolaChoiceChipColors(),
                                        border = com.nola.ui.components.nolaChoiceChipBorder(enabled = !validating, selected = selected),
                                        label = { Text(preset.label) },
                                        modifier = Modifier.testTag("data.sources.editor.imap.preset.${preset.id}")
                                    )
                                }
                            }
                        }
                    }
                }
                item {
                    OutlinedTextField(
                        value = location,
                        onValueChange = {
                            location = it
                            if (errorMessage != null) onClearError()
                        },
                        modifier = Modifier.fillMaxWidth().testTag("data.sources.editor.location"),
                        label = {
                            Text(
                                stringResource(
                                    if (kind == UnifiedDataSourceKind.Imap) R.string.data_sources_imap_server_label
                                    else R.string.data_sources_editor_location
                                )
                            )
                        },
                        placeholder = { Text(dataSourceLocationPlaceholder(kind)) },
                        supportingText = { Text(dataSourceLocationHint(kind)) },
                        keyboardOptions = KeyboardOptions(
                            keyboardType = if (kind == UnifiedDataSourceKind.Url || kind == UnifiedDataSourceKind.Rss) {
                                KeyboardType.Uri
                            } else {
                                KeyboardType.Text
                            }
                        ),
                        singleLine = true
                    )
                }
                if (kind == UnifiedDataSourceKind.Imap) {
                    item {
                        OutlinedTextField(
                            value = imapUsername,
                            onValueChange = {
                                imapUsername = it
                                if (errorMessage != null) onClearError()
                            },
                            modifier = Modifier.fillMaxWidth().testTag("data.sources.editor.imap.email"),
                            label = { Text(stringResource(R.string.data_sources_imap_email_label)) },
                            placeholder = { Text("you@gmail.com") },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email),
                            singleLine = true
                        )
                    }
                    item {
                        OutlinedTextField(
                            value = imapMailbox,
                            onValueChange = {
                                imapMailbox = it
                                if (errorMessage != null) onClearError()
                            },
                            modifier = Modifier.fillMaxWidth().testTag("data.sources.editor.imap.mailbox"),
                            label = { Text(stringResource(R.string.data_sources_imap_mailbox_label)) },
                            placeholder = { Text("INBOX") },
                            singleLine = true
                        )
                    }
                    item {
                        OutlinedTextField(
                            value = imapAppPassword,
                            onValueChange = {
                                imapAppPassword = it
                                if (errorMessage != null) onClearError()
                            },
                            modifier = Modifier.fillMaxWidth().testTag("data.sources.editor.imap.password"),
                            label = { Text(stringResource(R.string.data_sources_imap_password_label)) },
                            placeholder = { Text(stringResource(R.string.data_sources_imap_password_placeholder)) },
                            supportingText = { Text(stringResource(R.string.data_sources_imap_password_hint)) },
                            visualTransformation = PasswordVisualTransformation(),
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                            singleLine = true
                        )
                    }
                    item {
                        Surface(
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("data.sources.editor.imap.security_banner"),
                            shape = RoundedCornerShape(12.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.Top,
                                horizontalArrangement = Arrangement.spacedBy(11.dp)
                            ) {
                                Icon(
                                    imageVector = Icons.Filled.Shield,
                                    contentDescription = null,
                                    modifier = Modifier.padding(top = 2.dp).size(19.dp),
                                    tint = MaterialTheme.colorScheme.primary
                                )
                                Column(
                                    modifier = Modifier.weight(1f),
                                    verticalArrangement = Arrangement.spacedBy(3.dp)
                                ) {
                                    Text(
                                        text = stringResource(R.string.data_sources_imap_security_title),
                                        style = MaterialTheme.typography.labelLarge,
                                        fontWeight = FontWeight.SemiBold,
                                        color = MaterialTheme.colorScheme.onSurface
                                    )
                                    Text(
                                        text = stringResource(R.string.data_sources_imap_security_desc),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant
                                    )
                                }
                            }
                        }
                    }
                }
                item {
                    Text(stringResource(R.string.data_sources_editor_policy), style = MaterialTheme.typography.labelLarge)
                    DataSourceAccessPolicy.entries.forEach { candidate ->
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .clip(RoundedCornerShape(8.dp))
                                .selectable(
                                    selected = policy == candidate,
                                    onClick = {
                                        policy = candidate
                                        if (errorMessage != null) onClearError()
                                    },
                                    role = Role.RadioButton
                                )
                                .padding(vertical = 4.dp)
                                .testTag("data.sources.editor.policy.${candidate.name}"),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            RadioButton(
                                selected = policy == candidate,
                                onClick = null,
                                colors = com.nola.ui.components.nolaRadioButtonColors(),
                            )
                            Column(Modifier.weight(1f)) {
                                Text(policyLabel(candidate), style = MaterialTheme.typography.bodyMedium)
                                Text(policyDetail(candidate), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
                item {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .toggleable(
                                value = allowCloud,
                                role = Role.Switch,
                                onValueChange = {
                                    allowCloud = it
                                    if (errorMessage != null) onClearError()
                                }
                            )
                            .heightIn(min = 48.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text(stringResource(R.string.data_sources_editor_cloud), style = MaterialTheme.typography.bodyMedium)
                            Text(stringResource(R.string.data_sources_editor_cloud_hint), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        NolaSwitch(checked = allowCloud, onCheckedChange = null)
                    }
                }
                item {
                    OutlinedTextField(
                        value = maxAge,
                        onValueChange = {
                            maxAge = it.filter(Char::isDigit).take(5)
                            if (errorMessage != null) onClearError()
                        },
                        modifier = Modifier.fillMaxWidth().testTag("data.sources.editor.max_age"),
                        label = { Text(stringResource(R.string.data_sources_editor_max_age)) },
                        supportingText = { Text(stringResource(R.string.data_sources_editor_max_age_hint)) },
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        singleLine = true
                    )
                }
                source?.validationContract?.let { contract ->
                    item {
                        Surface(
                            shape = RoundedCornerShape(20.dp),
                            color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.38f),
                            border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder)
                        ) {
                            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(stringResource(R.string.data_sources_editor_contract), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                                Text(contract.readerDescription, style = MaterialTheme.typography.bodySmall)
                                if (contract.schemaFields.isNotEmpty()) {
                                    Text(contract.schemaFields.joinToString(" · "), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            }
                        }
                    }
                }
                item { Spacer(Modifier.height(8.dp)) }
            }
            errorMessage?.takeIf { it.isNotBlank() }?.let { error ->
                Surface(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 8.dp, bottom = 6.dp)
                        .testTag("data.sources.editor.error"),
                    shape = RoundedCornerShape(20.dp),
                    color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.72f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.28f)),
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.data_sources_validation_failed),
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = FontWeight.SemiBold,
                            color = MaterialTheme.colorScheme.onErrorContainer,
                        )
                        Text(
                            text = error,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onErrorContainer,
                        )
                    }
                }
            }
            HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            @OptIn(ExperimentalLayoutApi::class)
            FlowRow(
                modifier = Modifier.fillMaxWidth().padding(vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                onDelete?.let {
                    TextButton(
                        onClick = { showDeleteConfirmation = true },
                        enabled = !validating,
                        colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)
                    ) {
                        Icon(Icons.Filled.Delete, null, Modifier.size(16.dp))
                        Spacer(Modifier.size(5.dp))
                        Text(stringResource(R.string.common_delete))
                    }
                }
                TextButton(onClick = requestDismiss, enabled = !validating) {
                    Text(stringResource(R.string.common_cancel))
                }
                val testSaveEnabled = valid && !validating
                Button(
                    onClick = {
                        onTestAndSave(
                            (source ?: CustomDataSourceConfig(name = name, location = location)).copy(
                                name = name,
                                location = location,
                                kind = kind,
                                imapUsername = imapUsername.trim(),
                                imapMailbox = imapMailbox.trim().ifBlank { "INBOX" },
                                imapAppPassword = imapAppPassword,
                                accessPolicy = policy,
                                allowCloudContext = allowCloud,
                                maximumAgeMinutes = maxAge.toIntOrNull()?.coerceIn(
                                    DATA_SOURCE_MINIMUM_AGE_MINUTES,
                                    DATA_SOURCE_MAXIMUM_AGE_MINUTES
                                ) ?: 60
                            )
                        )
                    },
                    enabled = testSaveEnabled,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                    border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = testSaveEnabled),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp).testTag("data.sources.editor.test_save")
                ) {
                    if (validating) {
                        CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                        Spacer(Modifier.size(7.dp))
                    }
                    Text(stringResource(R.string.data_sources_editor_test_save))
                }
            }
        }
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
private fun dataSourceLocationHint(kind: UnifiedDataSourceKind): String = when (kind) {
    UnifiedDataSourceKind.Rss -> stringResource(R.string.data_sources_form_rss_hint)
    UnifiedDataSourceKind.Sqlite -> stringResource(R.string.data_sources_form_sqlite_hint)
    UnifiedDataSourceKind.Git -> stringResource(R.string.data_sources_form_git_hint)
    UnifiedDataSourceKind.Imap -> stringResource(R.string.data_sources_form_imap_hint)
    else -> stringResource(R.string.data_sources_editor_location_hint)
}

@Composable
private fun policyLabel(policy: DataSourceAccessPolicy): String = when (policy) {
    DataSourceAccessPolicy.DefaultEnabled -> stringResource(R.string.data_sources_policy_default)
    DataSourceAccessPolicy.ConversationOptIn -> stringResource(R.string.data_sources_policy_conversation)
    DataSourceAccessPolicy.AskWhenRelevant -> stringResource(R.string.data_sources_policy_ask)
    DataSourceAccessPolicy.Blocked -> stringResource(R.string.data_sources_policy_blocked)
}

@Composable
private fun policyDetail(policy: DataSourceAccessPolicy): String = when (policy) {
    DataSourceAccessPolicy.DefaultEnabled -> stringResource(R.string.data_sources_policy_default_detail)
    DataSourceAccessPolicy.ConversationOptIn -> stringResource(R.string.data_sources_policy_conversation_detail)
    DataSourceAccessPolicy.AskWhenRelevant -> stringResource(R.string.data_sources_policy_ask_detail)
    DataSourceAccessPolicy.Blocked -> stringResource(R.string.data_sources_policy_blocked_detail)
}

internal enum class SourceVisualState {
    Ready,
    Partial,
    NeedsPermission,
    Updating,
    Disabled,
    Empty,
    Error,
    Unavailable,
    Untested
}

internal fun healthVisualState(state: DataSourcesUiState): SourceVisualState {
    val health = state.health ?: return SourceVisualState.Updating
    if (state.isRefreshing && health.updatedAt == null) return SourceVisualState.Updating
    if (health.error != null) return SourceVisualState.Error
    if (health.availability != AndroidHealthAvailability.Available) return SourceVisualState.Unavailable
    if (health.permissionState != AndroidHealthPermissionState.Granted) return SourceVisualState.NeedsPermission
    if (health.missingPermissionCount > 0) return SourceVisualState.Partial
    return SourceVisualState.Ready
}

@Composable
private fun healthDetail(state: DataSourcesUiState, visualState: SourceVisualState): String {
    val health = state.health
    return when (visualState) {
        SourceVisualState.Ready -> stringResource(
            R.string.data_sources_health_ready_detail,
            health?.updatedAt?.let(::relativeTime).orEmpty()
        )
        SourceVisualState.Partial -> stringResource(
            R.string.data_sources_health_partial_detail,
            health?.missingPermissionCount ?: 0,
            health?.updatedAt?.let(::relativeTime).orEmpty()
        )
        SourceVisualState.NeedsPermission -> stringResource(R.string.data_sources_health_permission_detail)
        SourceVisualState.Updating -> stringResource(R.string.data_sources_runtime_updating_detail)
        SourceVisualState.Disabled -> stringResource(R.string.data_sources_status_disabled)
        SourceVisualState.Error -> stringResource(R.string.data_sources_health_error_detail)
        SourceVisualState.Unavailable -> if (health?.availability == AndroidHealthAvailability.ProviderUpdateRequired) {
            stringResource(R.string.data_health_update_required)
        } else {
            stringResource(R.string.data_sources_health_unavailable_detail)
        }
        SourceVisualState.Empty -> stringResource(R.string.data_sources_documents_empty_detail)
        SourceVisualState.Untested -> stringResource(R.string.data_sources_status_not_tested)
    }
}

@Composable
private fun DataReadinessHero(readyCount: Int, attentionCount: Int, lastReadAt: Instant?) {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surfaceVariant,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder)
    ) {
        Column(
            modifier = Modifier
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    color = MaterialTheme.colorScheme.primary.copy(alpha = 0.11f)
                ) {
                    Icon(
                        Icons.Filled.Storage,
                        contentDescription = null,
                        modifier = Modifier.padding(11.dp),
                        tint = MaterialTheme.colorScheme.primary
                    )
                }
                Column {
                    Text(stringResource(R.string.data_sources_readiness_title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                    Text(
                        stringResource(R.string.data_sources_readiness_body),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
            }
            Surface(
                shape = RoundedCornerShape(14.dp),
                color = MaterialTheme.colorScheme.surface.copy(alpha = if (com.nola.ui.components.NolaColors.isDark) 0.55f else 0.72f),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 10.dp, vertical = 10.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    ReadinessMetric(
                        stringResource(R.string.data_sources_metric_ready),
                        readyCount.toString(),
                        com.nola.ui.components.NolaColors.success,
                        Modifier.weight(1f),
                    )
                    Box(
                        Modifier
                            .width(1.dp)
                            .height(28.dp)
                            .background(com.nola.ui.components.NolaColors.hairlineBorder)
                    )
                    ReadinessMetric(
                        stringResource(R.string.data_sources_metric_attention),
                        attentionCount.toString(),
                        if (attentionCount > 0) com.nola.ui.components.NolaColors.warning else MaterialTheme.colorScheme.onSurfaceVariant,
                        Modifier.weight(1f),
                    )
                    Box(
                        Modifier
                            .width(1.dp)
                            .height(28.dp)
                            .background(com.nola.ui.components.NolaColors.hairlineBorder)
                    )
                    ReadinessMetric(
                        stringResource(R.string.data_sources_metric_last_read),
                        lastReadAt?.let(::relativeTime) ?: stringResource(R.string.data_sources_never_read),
                        MaterialTheme.colorScheme.onSurfaceVariant,
                        Modifier.weight(1f),
                    )
                }
            }
        }
    }
}

@Composable
private fun ReadinessMetric(label: String, value: String, tint: Color, modifier: Modifier = Modifier) {
    Column(
        modifier = modifier.padding(horizontal = 4.dp, vertical = 2.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(value, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(label, style = MaterialTheme.typography.labelSmall, color = tint, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(
        text = text,
        modifier = Modifier.padding(top = 4.dp, start = 2.dp),
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        fontWeight = FontWeight.SemiBold
    )
}

@Composable
@OptIn(ExperimentalLayoutApi::class)
private fun DataSourceCard(
    modifier: Modifier = Modifier,
    icon: ImageVector,
    title: String,
    detail: String,
    state: SourceVisualState,
    accessPolicy: DataSourceAccessPolicy? = null,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null
) {
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        tonalElevation = 0.dp,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder)
    ) {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Surface(
                    shape = RoundedCornerShape(13.dp),
                    color = sourceTint(state).copy(alpha = 0.10f)
                ) {
                    Icon(icon, contentDescription = null, modifier = Modifier.padding(10.dp), tint = sourceTint(state))
                }
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                    Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
                val stackAction = actionLabel != null && onAction != null &&
                    (maxWidth < 300.dp || LocalDensity.current.fontScale >= 1.3f)
                if (stackAction) {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        FlowRow(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            SourceStatusBadge(state)
                            accessPolicy?.let { policy ->
                                SourceMetadataPill(policyLabel(policy))
                            }
                        }
                        androidx.compose.material3.OutlinedButton(
                            onClick = onAction!!,
                            modifier = Modifier.align(Alignment.End).heightIn(min = 36.dp),
                            shape = CircleShape,
                            border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
                            contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 14.dp, vertical = 6.dp),
                        ) {
                            if (state == SourceVisualState.Updating) {
                                CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                                Spacer(Modifier.size(6.dp))
                            }
                            Text(actionLabel!!, style = MaterialTheme.typography.labelMedium, maxLines = 1, softWrap = false)
                        }
                    }
                } else {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        FlowRow(
                            modifier = Modifier.weight(1f),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            SourceStatusBadge(state)
                            accessPolicy?.let { policy ->
                                SourceMetadataPill(policyLabel(policy))
                            }
                        }
                        if (actionLabel != null && onAction != null) {
                            androidx.compose.material3.OutlinedButton(
                                onClick = onAction,
                                modifier = Modifier.heightIn(min = 36.dp),
                                shape = CircleShape,
                                border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
                                contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 14.dp, vertical = 6.dp),
                            ) {
                                if (state == SourceVisualState.Updating) {
                                    CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                                    Spacer(Modifier.size(6.dp))
                                }
                                Text(actionLabel, maxLines = 1, softWrap = false)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SourceStatusBadge(state: SourceVisualState) {
    val label = when (state) {
        SourceVisualState.Ready -> stringResource(R.string.data_sources_status_ready)
        SourceVisualState.Partial -> stringResource(R.string.data_sources_status_partial)
        SourceVisualState.NeedsPermission -> stringResource(R.string.data_sources_status_access_needed)
        SourceVisualState.Updating -> stringResource(R.string.data_sources_status_updating)
        SourceVisualState.Disabled -> stringResource(R.string.data_sources_status_disabled)
        SourceVisualState.Empty -> stringResource(R.string.data_sources_status_not_configured)
        SourceVisualState.Error -> stringResource(R.string.data_sources_status_error)
        SourceVisualState.Unavailable -> stringResource(R.string.data_sources_status_unavailable)
        SourceVisualState.Untested -> stringResource(R.string.data_sources_status_not_tested)
    }
    val icon = when (state) {
        SourceVisualState.Ready -> Icons.Filled.Check
        SourceVisualState.Updating -> Icons.Filled.Refresh
        else -> Icons.Filled.Warning
    }
    val tint = sourceTint(state)
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = tint.copy(alpha = 0.09f),
        border = BorderStroke(1.dp, tint.copy(alpha = 0.24f))
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(12.dp), tint = tint)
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
    instant.toEpochMilli(),
    System.currentTimeMillis(),
    DateUtils.MINUTE_IN_MILLIS,
    DateUtils.FORMAT_ABBREV_RELATIVE
).toString()

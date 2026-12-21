package com.nola.ui.screen.chat

import com.nola.ui.components.dismissImeOnBlankTap
import com.nola.ui.components.normalizeLatexForMarkwon
import com.nola.ui.components.NolaRootPageTitle
import com.nola.ui.components.NolaSize
import com.nola.ui.components.NolaListSearch
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.foundation.layout.heightIn
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.withStyle
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.HorizontalDivider
import androidx.compose.foundation.layout.imePadding
import androidx.compose.ui.res.painterResource
import androidx.compose.material3.OutlinedTextField
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.platform.testTag
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.ui.platform.LocalContext
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.nola.ui.components.nolaPageGutter
import com.nola.R
import com.nola.domain.model.Conversation
import com.nola.domain.model.ConversationTitlePresentationPolicy
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaEmptyState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.intOrNull
import java.text.DateFormat
import java.util.Date
import java.util.Locale

internal object AndroidConversationOrganizationPrefs {
    private const val PREFS_NAME = "nola_conversation_org_prefs"
    private const val KEY_GROUP_BY_WORKSPACE = "group_by_workspace"
    private const val KEY_AUTO_ARCHIVE_DAYS = "auto_archive_days"
    const val CORE_KEY_GROUP_BY_WORKSPACE = "conversations.group_by_workspace"
    const val CORE_KEY_AUTO_ARCHIVE_DAYS = "conversations.auto_archive_days"

    private fun runtimeOrNull(context: android.content.Context): com.nola.data.local.AndroidApplicationRuntime? =
        runCatching {
            dagger.hilt.android.EntryPointAccessors.fromApplication(
                context.applicationContext,
                HistoricalPartRuntimeEntryPoint::class.java,
            ).applicationRuntime()
        }.getOrNull()

    private fun parseBooleanSetting(rawJson: String): Boolean? = runCatching {
        val trimmed = rawJson.trim()
        if (trimmed.isEmpty() || trimmed == "null") return null
        val element = com.nola.core.NolaJson.Default.parseToJsonElement(trimmed)
        val inner = (element as? JsonObject)?.get("value") ?: element
        (inner as? JsonPrimitive)?.booleanOrNull
    }.getOrNull()

    private fun parseIntSetting(rawJson: String): Int? = runCatching {
        val trimmed = rawJson.trim()
        if (trimmed.isEmpty() || trimmed == "null") return null
        val element = com.nola.core.NolaJson.Default.parseToJsonElement(trimmed)
        val inner = (element as? JsonObject)?.get("value") ?: element
        (inner as? JsonPrimitive)?.intOrNull
    }.getOrNull()

    fun isGroupByWorkspace(context: android.content.Context): Boolean =
        context.getSharedPreferences(PREFS_NAME, android.content.Context.MODE_PRIVATE)
            .getBoolean(KEY_GROUP_BY_WORKSPACE, true)

    fun setGroupByWorkspace(context: android.content.Context, enabled: Boolean) {
        context.getSharedPreferences(PREFS_NAME, android.content.Context.MODE_PRIVATE)
            .edit().putBoolean(KEY_GROUP_BY_WORKSPACE, enabled).apply()
    }

    fun autoArchiveDays(context: android.content.Context): Int =
        context.getSharedPreferences(PREFS_NAME, android.content.Context.MODE_PRIVATE)
            .getInt(KEY_AUTO_ARCHIVE_DAYS, 7).coerceIn(0, 365)

    fun setAutoArchiveDays(context: android.content.Context, days: Int) {
        context.getSharedPreferences(PREFS_NAME, android.content.Context.MODE_PRIVATE)
            .edit().putInt(KEY_AUTO_ARCHIVE_DAYS, days.coerceIn(0, 365)).apply()
    }

    suspend fun syncFromCore(context: android.content.Context): Pair<Boolean, Int> =
        withContext(Dispatchers.IO) {
            val runtime = runtimeOrNull(context)
            var group = isGroupByWorkspace(context)
            var days = autoArchiveDays(context)
            if (runtime != null) {
                runCatching {
                    runtime.productSetting(CORE_KEY_GROUP_BY_WORKSPACE)
                        ?.let { parseBooleanSetting(it.valueJson) }
                }.getOrNull()?.let { coreGroup ->
                    group = coreGroup
                    setGroupByWorkspace(context, coreGroup)
                }
                runCatching {
                    runtime.productSetting(CORE_KEY_AUTO_ARCHIVE_DAYS)
                        ?.let { parseIntSetting(it.valueJson) }
                }.getOrNull()?.let { coreDays ->
                    days = coreDays.coerceIn(0, 365)
                    setAutoArchiveDays(context, days)
                }
            }
            group to days
        }

    suspend fun persistGroupByWorkspaceToCore(context: android.content.Context, enabled: Boolean) {
        setGroupByWorkspace(context, enabled)
        withContext(Dispatchers.IO) {
            val runtime = runtimeOrNull(context) ?: return@withContext
            runCatching {
                val existing = runtime.productSetting(CORE_KEY_GROUP_BY_WORKSPACE)
                    ?.let { parseBooleanSetting(it.valueJson) }
                if (existing != enabled) {
                    runtime.putProductSetting(
                        key = CORE_KEY_GROUP_BY_WORKSPACE,
                        valueJson = if (enabled) "true" else "false",
                        updatedAtMs = System.currentTimeMillis(),
                    )
                }
            }
        }
    }

    suspend fun persistAutoArchiveDaysToCore(context: android.content.Context, days: Int) {
        val clamped = days.coerceIn(0, 365)
        setAutoArchiveDays(context, clamped)
        withContext(Dispatchers.IO) {
            val runtime = runtimeOrNull(context) ?: return@withContext
            runCatching {
                val existing = runtime.productSetting(CORE_KEY_AUTO_ARCHIVE_DAYS)
                    ?.let { parseIntSetting(it.valueJson) }
                if (existing != clamped) {
                    runtime.putProductSetting(
                        key = CORE_KEY_AUTO_ARCHIVE_DAYS,
                        valueJson = clamped.toString(),
                        updatedAtMs = System.currentTimeMillis(),
                    )
                }
            }
        }
    }

    fun workspaceDisplayName(workspaceRoot: String?, defaultLabel: String): String {
        val cleaned = workspaceRoot?.trim()?.trimEnd('/', '\\').orEmpty()
        if (cleaned.isEmpty()) return defaultLabel
        return cleaned.substringAfterLast('/').substringAfterLast('\\').ifBlank { cleaned }
    }
}

internal data class WorkspaceConversationGroup(
    val key: String,
    val label: String,
    val items: List<Conversation>,
)

internal data class PartitionedConversations(
    val pinned: List<Conversation>,
    val active: List<Conversation>,
    val archived: List<Conversation>,
)

internal fun partitionConversations(
    conversations: List<Conversation>,
    pinnedIds: Set<String>,
    archivedIds: Set<String>,
    autoArchiveDays: Int = 7,
    currentConversationId: String? = null,
    nowMs: Long = System.currentTimeMillis(),
): PartitionedConversations {
    val pinned = mutableListOf<Conversation>()
    val active = mutableListOf<Conversation>()
    val archived = mutableListOf<Conversation>()
    val cutoffMs = if (autoArchiveDays > 0) nowMs - autoArchiveDays.toLong() * 86_400_000L else Long.MIN_VALUE
    for (conversation in conversations) {
        val refMs = conversation.lastUserMessageAt ?: conversation.lastActiveAt
        val autoArchived = autoArchiveDays > 0 &&
            conversation.id !in pinnedIds &&
            conversation.id != currentConversationId &&
            refMs > 0L &&
            refMs <= cutoffMs
        when {
            conversation.id in archivedIds || autoArchived -> archived += conversation
            conversation.id in pinnedIds -> pinned += conversation
            else -> active += conversation
        }
    }
    return PartitionedConversations(pinned = pinned, active = active, archived = archived)
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun ConversationListScreen(
    conversations: List<Conversation>,
    currentConversationId: String? = null,
    onConversationSelected: (String) -> Unit,
    onNewConversation: () -> Unit,
    onDeleteConversation: (String) -> Unit,
    search: String,
    onSearchChange: (String) -> Unit,
    listState: LazyListState,
    previews: Map<String, String>,
    draftFor: (String) -> String = { "" },
    activity: Map<String, ChatUiState>,
    experts: Map<String, List<String>> = emptyMap(),
    onLoadPreview: (String) -> Unit,
    error: String? = null,
    onRetry: () -> Unit = {},
    expertChildren: @Composable (Conversation) -> Unit = {},
    onRenameConversation: (String, String) -> Unit = { _, _ -> },
    pinnedConversationIds: Set<String> = emptySet(),
    archivedConversationIds: Set<String> = emptySet(),
    onTogglePinConversation: (String) -> Unit = {},
    onToggleArchiveConversation: (String) -> Unit = {},
) {
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var deleteTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var menuTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameDraft by rememberSaveable { mutableStateOf("") }
    var needsResponseOnly by rememberSaveable { mutableStateOf(false) }
    var filterExpanded by remember { mutableStateOf(false) }
    val showControls = conversations.isNotEmpty() || search.isNotEmpty() || needsResponseOnly
    val waitingCount = conversations.count { activity[it.id]?.isWaitingForUser == true }
    var archivedExpanded by rememberSaveable { mutableStateOf(false) }
    val context = LocalContext.current
    var groupByWorkspace by remember { mutableStateOf(AndroidConversationOrganizationPrefs.isGroupByWorkspace(context)) }
    var autoArchiveDays by remember { mutableStateOf(AndroidConversationOrganizationPrefs.autoArchiveDays(context)) }
    DisposableEffect(context) {
        val prefs = context.getSharedPreferences("nola_conversation_org_prefs", android.content.Context.MODE_PRIVATE)
        val listener = android.content.SharedPreferences.OnSharedPreferenceChangeListener { _, _ ->
            groupByWorkspace = AndroidConversationOrganizationPrefs.isGroupByWorkspace(context)
            autoArchiveDays = AndroidConversationOrganizationPrefs.autoArchiveDays(context)
        }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        onDispose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }
    LaunchedEffect(context) {
        val (coreGroup, coreDays) = AndroidConversationOrganizationPrefs.syncFromCore(context)
        groupByWorkspace = coreGroup
        autoArchiveDays = coreDays
    }
    var collapsedWorkspaces by remember { mutableStateOf<Set<String>>(emptySet()) }
    val defaultWorkspaceLabel = stringResource(R.string.conversations_default_workspace)
    val deleteTarget = deleteTargetId?.let { id -> conversations.firstOrNull { it.id == id } }
    val timeFmt = remember(Locale.getDefault()) { DateFormat.getTimeInstance(DateFormat.SHORT, Locale.getDefault()) }
    val dayFmt = remember(Locale.getDefault()) { DateFormat.getDateInstance(DateFormat.SHORT, Locale.getDefault()) }


    renameTargetId?.let { targetId ->
        val renameEnabled = renameDraft.trim().isNotEmpty()
        com.nola.ui.components.NolaAlertDialog(
            modifier = Modifier.dismissImeOnBlankTap(),
            onDismissRequest = { renameTargetId = null },
            title = { Text(stringResource(R.string.chat_rename_conversation)) },
            text = {
                OutlinedTextField(
                    value = renameDraft,
                    onValueChange = { renameDraft = it },
                    singleLine = true,
                    label = { Text(stringResource(R.string.chat_conversation_title_hint)) },
                    modifier = Modifier.fillMaxWidth()
                )
            },
            confirmButton = {
                com.nola.ui.components.NolaActionButton(
                    onClick = { onRenameConversation(targetId, renameDraft); renameTargetId = null },
                    enabled = renameEnabled,
                    modifier = Modifier.heightIn(min = 44.dp),
                ) { Text(stringResource(R.string.common_save)) }
            },
            dismissButton = {
                TextButton(onClick = { renameTargetId = null }) {
                    Text(stringResource(R.string.common_cancel))
                }
            }
        )
    }

    deleteTarget?.let { target ->
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { deleteTargetId = null },
            title = { Text(stringResource(R.string.conversation_delete_title)) },
            text = {
                Text(
                    stringResource(
                        R.string.conversation_delete_message,
                        ConversationTitlePresentationPolicy.displayTitle(
                            target.title,
                            target.id,
                            stringResource(R.string.conversation_untitled),
                        ),
                    )
                )
            },
            confirmButton = {
                com.nola.ui.components.NolaActionButton(
                    onClick = { onDeleteConversation(target.id); deleteTargetId = null },
                    destructive = true,
                    modifier = Modifier.heightIn(min = 44.dp),
                ) { Text(stringResource(R.string.common_delete)) }
            },
            dismissButton = {
                TextButton(onClick = { deleteTargetId = null }) {
                    Text(stringResource(R.string.common_cancel))
                }
            }
        )
    }

    val isDark = NolaColors.isDark
    val ambientBg = remember(isDark) {
        androidx.compose.ui.graphics.Brush.verticalGradient(
            colors = if (isDark) {
                listOf(
                    androidx.compose.ui.graphics.Color(0xFF141821),
                    androidx.compose.ui.graphics.Color(0xFF0A0C10),
                )
            } else {
                listOf(
                    androidx.compose.ui.graphics.Color(0xFFF6F8FC),
                    androidx.compose.ui.graphics.Color(0xFFF2F3F7),
                )
            }
        )
    }
    Scaffold(
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        modifier = Modifier.fillMaxSize().background(ambientBg),
        contentWindowInsets = WindowInsets(0),
        topBar = {
            NolaRootPageTitle(stringResource(R.string.conversations_title), Modifier.padding(horizontal = nolaPageGutter())) {
                val actionTarget = Modifier.size(NolaSize.rowCompact, NolaSize.rowStandard)
                if (showControls) {
                    Box {
                        IconButton(
                            onClick = { focusManager.clearFocus(); filterExpanded = true },
                            modifier = actionTarget.testTag("chat.conversations.filter").semantics { selected = needsResponseOnly },
                        ) {
                            Icon(Icons.Filled.FilterList, stringResource(R.string.conversations_filter), Modifier.size(21.dp))
                        }
                        DropdownMenu(expanded = filterExpanded, onDismissRequest = { filterExpanded = false }) {
                            val waiting = stringResource(R.string.conversations_waiting)
                            listOf(stringResource(R.string.activity_all), if (waitingCount > 0) "$waiting ($waitingCount)" else waiting)
                                .forEachIndexed { index, label ->
                                    val waitingOnly = index == 1
                                    DropdownMenuItem(
                                        text = { Text(label) },
                                        trailingIcon = { if (waitingOnly == needsResponseOnly) Icon(Icons.Filled.Check, null) },
                                        onClick = { needsResponseOnly = waitingOnly; filterExpanded = false },
                                    )
                                }
                        }
                    }
                }
                IconButton(onClick = onNewConversation, modifier = actionTarget.testTag("chat.conversations.new")) {
                    Icon(painterResource(R.drawable.nola_edit), stringResource(R.string.chat_new_chat))
                }
            }
        }
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).imePadding(), horizontalAlignment = Alignment.CenterHorizontally) {
            if (showControls) {
                NolaListSearch(
                    search, stringResource(R.string.conversations_search_title), onSearchChange,
                    onSearch = { focusManager.clearFocus(); keyboard?.hide() },
                    onClear = { onSearchChange("") },
                    modifier = Modifier.widthIn(max = 720.dp).padding(horizontal = nolaPageGutter())
                        .testTag("chat.conversations.search"),
                )
            }
            if (error != null) {
                Text(error, Modifier.padding(horizontal = nolaPageGutter(), vertical = 8.dp), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = onRetry) { Text(stringResource(R.string.common_retry)) }
            }
            if (needsResponseOnly) {
                Box(Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(horizontal = nolaPageGutter())) {
                    TextButton(onClick = { needsResponseOnly = false }, modifier = Modifier.testTag("chat.conversations.filter.clear")) {
                        Icon(Icons.Filled.Close, stringResource(R.string.notifications_reset_filters), Modifier.size(16.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(stringResource(R.string.conversations_waiting))
                    }
                }
            }
            // The lazy rows request their own drafts. Only a text search needs
            // to inspect drafts outside the viewport.
            val query = search.trim()
            val visible = if (!needsResponseOnly && query.isEmpty()) conversations else conversations.filter {
                (!needsResponseOnly || activity[it.id]?.isWaitingForUser == true) &&
                    (query.isEmpty() || it.title.orEmpty().contains(query, true) || previews[it.id].orEmpty().contains(query, true) ||
                        draftFor(it.id).contains(query, true))
            }
            val partitioned = remember(visible, pinnedConversationIds, archivedConversationIds, autoArchiveDays, currentConversationId) {
                partitionConversations(
                    conversations = visible,
                    pinnedIds = pinnedConversationIds,
                    archivedIds = archivedConversationIds,
                    autoArchiveDays = autoArchiveDays,
                    currentConversationId = currentConversationId,
                )
            }
            val workspaceGroups = remember(partitioned.active, groupByWorkspace, search, defaultWorkspaceLabel) {
                if (!groupByWorkspace || search.isNotBlank()) {
                    emptyList()
                } else {
                    val byKey = LinkedHashMap<String, MutableList<Conversation>>()
                    for (conv in partitioned.active) {
                        val key = conv.workspaceRoot?.trim().orEmpty()
                        byKey.getOrPut(key) { mutableListOf() }.add(conv)
                    }
                    byKey.entries
                        .sortedByDescending { entry -> entry.value.maxOfOrNull { it.lastActiveAt } ?: 0L }
                        .map { (key, list) ->
                            WorkspaceConversationGroup(
                                key = key,
                                label = AndroidConversationOrganizationPrefs.workspaceDisplayName(key, defaultWorkspaceLabel),
                                items = list,
                            )
                        }
                }
            }
            val showArchivedItems = archivedExpanded || search.isNotBlank()
            LazyColumn(
                state = listState,
                contentPadding = PaddingValues(top = 8.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.widthIn(max = 720.dp).fillMaxSize().testTag("chat.conversations.list")
            ) {
                if (visible.isEmpty()) item {
                    val unfiltered = search.isBlank() && !needsResponseOnly
                    NolaEmptyState(
                        icon = if (unfiltered) Icons.AutoMirrored.Filled.Chat else Icons.Filled.Search,
                        title = stringResource(if (unfiltered) R.string.conversations_empty_message else R.string.conversations_no_results),
                        action = if (unfiltered) { {
                            TextButton(onClick = onNewConversation) { Text(stringResource(R.string.chat_new_chat)) }
                        } } else null,
                    )
                }
                if (partitioned.pinned.isNotEmpty()) {
                    item(key = "section.pinned") {
                        Text(
                            text = stringResource(R.string.conversations_section_pinned),
                            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier
                                .padding(horizontal = nolaPageGutter(), vertical = 6.dp)
                                .testTag("chat.conversations.section.pinned")
                        )
                    }
                    items(partitioned.pinned, key = { it.id }) { conv ->
                        ConversationListRow(
                            conv = conv,
                            isCurrent = currentConversationId != null && conv.id == currentConversationId,
                            isPinned = true,
                            isArchived = false,
                            showDivider = conv.id != partitioned.pinned.lastOrNull()?.id,
                            menuExpanded = menuTargetId == conv.id,
                            onOpenMenu = { menuTargetId = conv.id },
                            onDismissMenu = { menuTargetId = null },
                            onSelect = { onConversationSelected(conv.id) },
                            onLoadPreview = onLoadPreview,
                            onTogglePin = { onTogglePinConversation(conv.id) },
                            onToggleArchive = { onToggleArchiveConversation(conv.id) },
                            onRename = { displayedTitle ->
                                renameTargetId = conv.id
                                renameDraft = displayedTitle
                            },
                            onDelete = { deleteTargetId = conv.id },
                            live = activity[conv.id],
                            draft = draftFor(conv.id),
                            previewText = previews[conv.id].orEmpty(),
                            timeFmt = timeFmt,
                            dayFmt = dayFmt,
                        )
                    }
                }
                if (groupByWorkspace && search.isBlank() && workspaceGroups.isNotEmpty()) {
                    workspaceGroups.forEach { group ->
                        val isCollapsed = group.key in collapsedWorkspaces
                        item(key = "section.workspace.${group.key}") {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(top = 6.dp)
                                    .clickable {
                                        collapsedWorkspaces = if (isCollapsed) {
                                            collapsedWorkspaces - group.key
                                        } else {
                                            collapsedWorkspaces + group.key
                                        }
                                    }
                                    .padding(horizontal = nolaPageGutter(), vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Icon(
                                    imageVector = if (isCollapsed) Icons.Filled.ExpandMore else Icons.Filled.ExpandLess,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.size(16.dp),
                                )
                                Icon(
                                    imageVector = Icons.Filled.Folder,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.size(15.dp),
                                )
                                Text(
                                    text = group.label,
                                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                                Text(
                                    text = group.items.size.toString(),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                        if (!isCollapsed) {
                            items(group.items, key = { it.id }) { conv ->
                                ConversationListRow(
                                    conv = conv,
                                    isCurrent = currentConversationId != null && conv.id == currentConversationId,
                                    isPinned = false,
                                    isArchived = false,
                                    showDivider = conv.id != group.items.lastOrNull()?.id,
                                    menuExpanded = menuTargetId == conv.id,
                                    onOpenMenu = { menuTargetId = conv.id },
                                    onDismissMenu = { menuTargetId = null },
                                    onSelect = { onConversationSelected(conv.id) },
                                    onLoadPreview = onLoadPreview,
                                    onTogglePin = { onTogglePinConversation(conv.id) },
                                    onToggleArchive = { onToggleArchiveConversation(conv.id) },
                                    onRename = { displayedTitle ->
                                        renameTargetId = conv.id
                                        renameDraft = displayedTitle
                                    },
                                    onDelete = { deleteTargetId = conv.id },
                                    live = activity[conv.id],
                                    draft = draftFor(conv.id),
                                    previewText = previews[conv.id].orEmpty(),
                                    timeFmt = timeFmt,
                                    dayFmt = dayFmt,
                                )
                            }
                        }
                    }
                } else {
                if (partitioned.pinned.isNotEmpty() && partitioned.active.isNotEmpty()) {
                    item(key = "section.recent") {
                        Text(
                            stringResource(R.string.conversations_section_recent),
                            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = nolaPageGutter(), vertical = 8.dp)
                                .testTag("chat.conversations.section.recent")
                        )
                    }
                }
                items(partitioned.active, key = { it.id }) { conv ->
                    ConversationListRow(
                        conv = conv,
                        isCurrent = currentConversationId != null && conv.id == currentConversationId,
                        isPinned = false,
                        isArchived = false,
                        showDivider = conv.id != partitioned.active.lastOrNull()?.id,
                        menuExpanded = menuTargetId == conv.id,
                        onOpenMenu = { menuTargetId = conv.id },
                        onDismissMenu = { menuTargetId = null },
                        onSelect = { onConversationSelected(conv.id) },
                        onLoadPreview = onLoadPreview,
                        onTogglePin = { onTogglePinConversation(conv.id) },
                        onToggleArchive = { onToggleArchiveConversation(conv.id) },
                        onRename = { displayedTitle ->
                            renameTargetId = conv.id
                            renameDraft = displayedTitle
                        },
                        onDelete = { deleteTargetId = conv.id },
                        live = activity[conv.id],
                        draft = draftFor(conv.id),
                        previewText = previews[conv.id].orEmpty(),
                        timeFmt = timeFmt,
                        dayFmt = dayFmt,
                    )
                }
                }
                if (partitioned.archived.isNotEmpty()) {
                    item(key = "section.archived") {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(top = 8.dp)
                                .clickable { archivedExpanded = !archivedExpanded }
                                .padding(horizontal = nolaPageGutter(), vertical = 10.dp)
                                .testTag("chat.conversations.archived.toggle"),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = stringResource(R.string.conversations_section_archived, partitioned.archived.size),
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Icon(
                                imageVector = if (showArchivedItems) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                    if (showArchivedItems) {
                        items(partitioned.archived, key = { it.id }) { conv ->
                            ConversationListRow(
                                conv = conv,
                                isCurrent = currentConversationId != null && conv.id == currentConversationId,
                                isPinned = false,
                                isArchived = true,
                                showDivider = conv.id != partitioned.archived.lastOrNull()?.id,
                                menuExpanded = menuTargetId == conv.id,
                                onOpenMenu = { menuTargetId = conv.id },
                                onDismissMenu = { menuTargetId = null },
                                onSelect = { onConversationSelected(conv.id) },
                                onLoadPreview = onLoadPreview,
                                onTogglePin = { onTogglePinConversation(conv.id) },
                                onToggleArchive = { onToggleArchiveConversation(conv.id) },
                                onRename = { displayedTitle ->
                                    renameTargetId = conv.id
                                    renameDraft = displayedTitle
                                },
                                onDelete = { deleteTargetId = conv.id },
                                live = activity[conv.id],
                                draft = draftFor(conv.id),
                                previewText = previews[conv.id].orEmpty(),
                                timeFmt = timeFmt,
                                dayFmt = dayFmt,
                            )
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ConversationListRow(
    conv: Conversation,
    isCurrent: Boolean,
    isPinned: Boolean,
    isArchived: Boolean,
    showDivider: Boolean,
    menuExpanded: Boolean,
    onOpenMenu: () -> Unit,
    onDismissMenu: () -> Unit,
    onSelect: () -> Unit,
    onLoadPreview: (String) -> Unit,
    onTogglePin: () -> Unit,
    onToggleArchive: () -> Unit,
    onRename: (String) -> Unit,
    onDelete: () -> Unit,
    live: ChatUiState?,
    draft: String,
    previewText: String,
    timeFmt: DateFormat,
    dayFmt: DateFormat,
) {
    LaunchedEffect(conv.id, conv.lastActiveAt) { onLoadPreview(conv.id) }
    val displayedTitle = ConversationTitlePresentationPolicy.displayTitle(
        conv.title,
        conv.id,
        stringResource(R.string.chat_new_chat)
    )
    val isBusy = live?.processingState?.blocksInput == true
    val gutter = nolaPageGutter()
    val marker = MaterialTheme.colorScheme.onSurface
    val menuLabel = stringResource(R.string.conversation_more_options, displayedTitle)
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 64.dp)
                .semantics { selected = isCurrent }
                .drawBehind {
                    if (isCurrent) {
                        val x = if (layoutDirection == androidx.compose.ui.unit.LayoutDirection.Ltr) 6.dp.toPx() else size.width - 6.dp.toPx()
                        val half = 10.dp.toPx()
                        drawLine(marker, Offset(x, center.y - half), Offset(x, center.y + half), 2.5.dp.toPx())
                    }
                }
                .combinedClickable(onClick = onSelect, onLongClick = onOpenMenu)
                .testTag("chat.conversation.${conv.id}")
                .padding(horizontal = gutter, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                displayedTitle,
                style = MaterialTheme.typography.bodyLarge.copy(
                    fontSize = 16.sp, lineHeight = 22.sp,
                    fontWeight = if (isCurrent) FontWeight.SemiBold else FontWeight.Medium,
                ),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            val status = when {
                draft.isNotBlank() -> stringResource(R.string.chat_draft)
                live?.isWaitingForUser == true -> stringResource(R.string.conversations_waiting)
                live?.processingState?.blocksInput == true -> stringResource(R.string.conversations_running)
                else -> null
            }
            val message = live?.currentResponse?.takeIf { it.isNotBlank() } ?: previewText
            val formulaLabel = stringResource(R.string.chat_formula_preview)
            val preview = if (draft.isNotBlank()) draft.lineSequence().firstOrNull { it.isNotBlank() }.orEmpty()
                else remember(message, formulaLabel) { conversationExcerpt(message, formulaLabel) }
            Text(
                buildAnnotatedString {
                    if (status != null) {
                        val tint = if (draft.isNotBlank() || live?.isWaitingForUser == true) NolaColors.warning else marker
                        withStyle(SpanStyle(color = tint, fontWeight = FontWeight.Medium)) { append(status) }
                        if (preview.isNotBlank()) append(" · ")
                    }
                    append(preview)
                },
                style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp, lineHeight = 20.sp),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
        }
        Spacer(Modifier.width(10.dp))
        Box {
            Column(
                modifier = Modifier.widthIn(min = 48.dp).heightIn(min = 48.dp)
                    .clickable(role = Role.Button, onClick = onOpenMenu)
                    .semantics { contentDescription = menuLabel },
                horizontalAlignment = Alignment.End,
                verticalArrangement = Arrangement.SpaceBetween,
            ) {
                if (conv.lastActiveAt > 0L) {
                    Text(
                        (if (android.text.format.DateUtils.isToday(conv.lastActiveAt)) timeFmt else dayFmt).format(Date(conv.lastActiveAt)),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 18.sp),
                        color = NolaColors.inkMuted,
                        maxLines = 1,
                    )
                }
                Icon(Icons.Filled.MoreHoriz, null, Modifier.size(18.dp), tint = NolaColors.inkMuted)
            }
            DropdownMenu(
                expanded = menuExpanded,
                onDismissRequest = onDismissMenu
            ) {
                if (!isArchived) {
                    DropdownMenuItem(
                        text = { Text(stringResource(if (isPinned) R.string.conversation_unpin else R.string.conversation_pin)) },
                        onClick = {
                            onDismissMenu()
                            onTogglePin()
                        }
                    )
                }
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.chat_rename_conversation)) },
                    onClick = {
                        onDismissMenu()
                        onRename(displayedTitle)
                    }
                )
                DropdownMenuItem(
                    text = { Text(stringResource(if (isArchived) R.string.conversation_unarchive else R.string.conversation_archive)) },
                    onClick = {
                        onDismissMenu()
                        onToggleArchive()
                    }
                )
                DropdownMenuItem(
                    text = {
                        Text(
                            stringResource(R.string.common_delete),
                            color = if (!isBusy) NolaColors.danger else NolaColors.danger.copy(alpha = 0.38f)
                        )
                    },
                    enabled = !isBusy,
                    onClick = {
                        onDismissMenu()
                        onDelete()
                    }
                )
            }
        }
        }
        if (showDivider) {
            HorizontalDivider(
                modifier = Modifier.padding(horizontal = gutter),
                thickness = 0.5.dp,
                color = NolaColors.hairlineBorder,
            )
        }
    }
}

private val headingMarker = Regex("""(?m)^[ \t]*(?:#{1,6}|>|[-+*])[ \t]+""")
private val markdownLink = Regex(com.nola.data.local.CorePresentationPolicy.excerptLinkPattern)
private val pairedMarkers = Regex("""(\*\*|`+|~~)(.+?)\1""")
private val excerptWhitespace = Regex("""\s+""")

// Keep the source text intact for search and for the conversation itself.
private fun conversationExcerpt(message: String, formulaLabel: String): String =
    normalizeLatexForMarkwon(message.take(320), previewLabel = formulaLabel)
        .replace(headingMarker, "")
        .replace(markdownLink, "$1")
        .replace(pairedMarkers, "$2")
        .replace(excerptWhitespace, " ")
        .trim()

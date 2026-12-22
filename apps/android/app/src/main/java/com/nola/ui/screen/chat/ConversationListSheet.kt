package com.nola.ui.screen.chat

import android.content.*
import android.text.format.DateUtils
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.platform.*
import androidx.compose.ui.res.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import com.nola.R
import com.nola.core.NolaJson
import com.nola.data.local.*
import com.nola.domain.model.*
import com.nola.ui.components.*
import dagger.hilt.android.EntryPointAccessors
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import java.text.DateFormat
import java.util.*

internal object AndroidConversationOrganizationPrefs {
    private const val PREFS_NAME = "nola_conversation_org_prefs"
    private const val KEY_GROUP_BY_WORKSPACE = "group_by_workspace"
    private const val KEY_AUTO_ARCHIVE_DAYS = "auto_archive_days"
    const val CORE_KEY_GROUP_BY_WORKSPACE = "conversations.group_by_workspace"
    const val CORE_KEY_AUTO_ARCHIVE_DAYS = "conversations.auto_archive_days"

    private fun prefs(context: Context): SharedPreferences =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private fun runtimeOrNull(context: Context): AndroidApplicationRuntime? = runCatching {
        EntryPointAccessors.fromApplication(context.applicationContext, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
    }.getOrNull()

    private fun parseSettingPrimitive(rawJson: String): JsonPrimitive? = runCatching {
        val trimmed = rawJson.trim()
        if (trimmed.isEmpty() || trimmed == "null") return null
        val element = NolaJson.Default.parseToJsonElement(trimmed)
        ((element as? JsonObject)?.get("value") ?: element) as? JsonPrimitive
    }.getOrNull()

    fun isGroupByWorkspace(context: Context): Boolean = prefs(context).getBoolean(KEY_GROUP_BY_WORKSPACE, true)
    fun setGroupByWorkspace(context: Context, enabled: Boolean) = prefs(context).edit().putBoolean(KEY_GROUP_BY_WORKSPACE, enabled).apply()
    fun autoArchiveDays(context: Context): Int = prefs(context).getInt(KEY_AUTO_ARCHIVE_DAYS, 7).coerceIn(0, 365)
    fun setAutoArchiveDays(context: Context, days: Int) = prefs(context).edit().putInt(KEY_AUTO_ARCHIVE_DAYS, days.coerceIn(0, 365)).apply()

    suspend fun syncFromCore(context: Context): Pair<Boolean, Int> = withContext(Dispatchers.IO) {
        val runtime = runtimeOrNull(context)
        var group = isGroupByWorkspace(context)
        var days = autoArchiveDays(context)
        if (runtime != null) {
            runCatching { runtime.productSetting(CORE_KEY_GROUP_BY_WORKSPACE)?.let { parseSettingPrimitive(it.valueJson)?.booleanOrNull } }
                .getOrNull()?.let { group = it; setGroupByWorkspace(context, it) }
            runCatching { runtime.productSetting(CORE_KEY_AUTO_ARCHIVE_DAYS)?.let { parseSettingPrimitive(it.valueJson)?.intOrNull } }
                .getOrNull()?.let { days = it.coerceIn(0, 365); setAutoArchiveDays(context, days) }
        }
        group to days
    }

    private suspend fun <T> persistCoreSetting(context: Context, key: String, desired: T, valueJson: String, decode: (JsonPrimitive) -> T?) {
        withContext(Dispatchers.IO) {
            val runtime = runtimeOrNull(context) ?: return@withContext
            runCatching {
                val existing = runtime.productSetting(key)?.let { parseSettingPrimitive(it.valueJson)?.let(decode) }
                if (existing != desired) runtime.putProductSetting(key = key, valueJson = valueJson, updatedAtMs = System.currentTimeMillis())
            }
        }
    }

    suspend fun persistGroupByWorkspaceToCore(context: Context, enabled: Boolean) {
        setGroupByWorkspace(context, enabled)
        persistCoreSetting(context, CORE_KEY_GROUP_BY_WORKSPACE, enabled, if (enabled) "true" else "false") { it.booleanOrNull }
    }

    suspend fun persistAutoArchiveDaysToCore(context: Context, days: Int) {
        val clamped = days.coerceIn(0, 365)
        setAutoArchiveDays(context, clamped)
        persistCoreSetting(context, CORE_KEY_AUTO_ARCHIVE_DAYS, clamped, clamped.toString()) { it.intOrNull }
    }

    fun workspaceDisplayName(workspaceRoot: String?, defaultLabel: String): String {
        val cleaned = workspaceRoot?.trim()?.trimEnd('/', '\\').orEmpty()
        if (cleaned.isEmpty()) return defaultLabel
        return cleaned.substringAfterLast('/').substringAfterLast('\\').ifBlank { cleaned }
    }
}

internal data class WorkspaceConversationGroup(val key: String, val label: String, val items: List<Conversation>)
internal data class PartitionedConversations(val pinned: List<Conversation>, val active: List<Conversation>, val archived: List<Conversation>)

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
        val autoArchived = autoArchiveDays > 0 && conversation.id !in pinnedIds &&
            conversation.id != currentConversationId && refMs > 0L && refMs <= cutoffMs
        when {
            conversation.id in archivedIds || autoArchived -> archived += conversation
            conversation.id in pinnedIds -> pinned += conversation
            else -> active += conversation
        }
    }
    return PartitionedConversations(pinned, active, archived)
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
        val prefs = context.getSharedPreferences("nola_conversation_org_prefs", Context.MODE_PRIVATE)
        val listener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ ->
            groupByWorkspace = AndroidConversationOrganizationPrefs.isGroupByWorkspace(context)
            autoArchiveDays = AndroidConversationOrganizationPrefs.autoArchiveDays(context)
        }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        onDispose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }
    LaunchedEffect(context) {
        val (coreGroup, coreDays) = AndroidConversationOrganizationPrefs.syncFromCore(context)
        groupByWorkspace = coreGroup; autoArchiveDays = coreDays
    }
    var collapsedWorkspaces by remember { mutableStateOf<Set<String>>(emptySet()) }
    val defaultWorkspaceLabel = stringResource(R.string.conversations_default_workspace)
    val deleteTarget = deleteTargetId?.let { id -> conversations.firstOrNull { it.id == id } }
    val timeFmt = remember(Locale.getDefault()) { DateFormat.getTimeInstance(DateFormat.SHORT, Locale.getDefault()) }
    val dayFmt = remember(Locale.getDefault()) { DateFormat.getDateInstance(DateFormat.SHORT, Locale.getDefault()) }

    renameTargetId?.let { targetId ->
        NolaAlertDialog(
            modifier = Modifier.dismissImeOnBlankTap(),
            onDismissRequest = { renameTargetId = null },
            title = { Text(stringResource(R.string.chat_rename_conversation)) },
            text = { OutlinedTextField(renameDraft, { renameDraft = it }, singleLine = true, label = { Text(stringResource(R.string.chat_conversation_title_hint)) }, modifier = Modifier.fillMaxWidth()) },
            confirmButton = {
                NolaActionButton(onClick = { onRenameConversation(targetId, renameDraft); renameTargetId = null }, enabled = renameDraft.trim().isNotEmpty(), modifier = Modifier.heightIn(min = 44.dp)) {
                    Text(stringResource(R.string.common_save))
                }
            },
            dismissButton = { TextButton(onClick = { renameTargetId = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }

    deleteTarget?.let { target ->
        NolaAlertDialog(
            onDismissRequest = { deleteTargetId = null },
            title = { Text(stringResource(R.string.conversation_delete_title)) },
            text = { Text(stringResource(R.string.conversation_delete_message, ConversationTitlePresentationPolicy.displayTitle(target.title, target.id, stringResource(R.string.conversation_untitled)))) },
            confirmButton = {
                NolaActionButton(onClick = { onDeleteConversation(target.id); deleteTargetId = null }, destructive = true, modifier = Modifier.heightIn(min = 44.dp)) {
                    Text(stringResource(R.string.common_delete))
                }
            },
            dismissButton = { TextButton(onClick = { deleteTargetId = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }

    val isDark = NolaColors.isDark
    val ambientBg = remember(isDark) {
        Brush.verticalGradient(if (isDark) listOf(Color(0xFF141821), Color(0xFF0A0C10)) else listOf(Color(0xFFF6F8FC), Color(0xFFF2F3F7)))
    }
    Scaffold(
        containerColor = Color.Transparent,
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
                        ) { Icon(Icons.Filled.FilterList, stringResource(R.string.conversations_filter), Modifier.size(21.dp)) }
                        DropdownMenu(expanded = filterExpanded, onDismissRequest = { filterExpanded = false }) {
                            val waiting = stringResource(R.string.conversations_waiting)
                            listOf(stringResource(R.string.activity_all), if (waitingCount > 0) "$waiting ($waitingCount)" else waiting).forEachIndexed { index, label ->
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
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).imePadding(), horizontalAlignment = Alignment.CenterHorizontally) {
            if (showControls) NolaListSearch(
                search, stringResource(R.string.conversations_search_title), onSearchChange,
                onSearch = { focusManager.clearFocus(); keyboard?.hide() }, onClear = { onSearchChange("") },
                modifier = Modifier.widthIn(max = 720.dp).padding(horizontal = nolaPageGutter()).testTag("chat.conversations.search"),
            )
            if (error != null) {
                Text(error, Modifier.padding(horizontal = nolaPageGutter(), vertical = 8.dp), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = onRetry) { Text(stringResource(R.string.common_retry)) }
            }
            if (needsResponseOnly) Box(Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(horizontal = nolaPageGutter())) {
                TextButton(onClick = { needsResponseOnly = false }, modifier = Modifier.testTag("chat.conversations.filter.clear")) {
                    Icon(Icons.Filled.Close, stringResource(R.string.notifications_reset_filters), Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text(stringResource(R.string.conversations_waiting))
                }
            }
            val query = search.trim()
            val visible = if (!needsResponseOnly && query.isEmpty()) conversations else conversations.filter {
                (!needsResponseOnly || activity[it.id]?.isWaitingForUser == true) &&
                    (query.isEmpty() || it.title.orEmpty().contains(query, true) || previews[it.id].orEmpty().contains(query, true) || draftFor(it.id).contains(query, true))
            }
            val partitioned = remember(visible, pinnedConversationIds, archivedConversationIds, autoArchiveDays, currentConversationId) {
                partitionConversations(visible, pinnedConversationIds, archivedConversationIds, autoArchiveDays, currentConversationId)
            }
            val workspaceGroups = remember(partitioned.active, groupByWorkspace, search, defaultWorkspaceLabel) {
                if (!groupByWorkspace || search.isNotBlank()) emptyList()
                else partitioned.active.groupByTo(LinkedHashMap()) { it.workspaceRoot?.trim().orEmpty() }.entries
                    .sortedByDescending { e -> e.value.maxOfOrNull { it.lastActiveAt } ?: 0L }
                    .map { (k, list) -> WorkspaceConversationGroup(k, AndroidConversationOrganizationPrefs.workspaceDisplayName(k, defaultWorkspaceLabel), list) }
            }
            val showArchivedItems = archivedExpanded || search.isNotBlank()
            fun LazyListScope.conversationRows(list: List<Conversation>, isPinned: Boolean, isArchived: Boolean) {
                items(list, key = { it.id }, contentType = { "conversation_row" }) { conv ->
                    ConversationListRow(
                        conv = conv, isCurrent = currentConversationId != null && conv.id == currentConversationId,
                        isPinned = isPinned, isArchived = isArchived, showDivider = conv.id != list.lastOrNull()?.id,
                        menuExpanded = menuTargetId == conv.id, onOpenMenu = { menuTargetId = conv.id }, onDismissMenu = { menuTargetId = null },
                        onSelect = { onConversationSelected(conv.id) }, onLoadPreview = onLoadPreview,
                        onTogglePin = { onTogglePinConversation(conv.id) }, onToggleArchive = { onToggleArchiveConversation(conv.id) },
                        onRename = { renameTargetId = conv.id; renameDraft = it }, onDelete = { deleteTargetId = conv.id },
                        live = activity[conv.id], draft = draftFor(conv.id), previewText = previews[conv.id].orEmpty(),
                        timeFmt = timeFmt, dayFmt = dayFmt,
                    )
                }
            }
            LazyColumn(
                state = listState, contentPadding = PaddingValues(top = 8.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.widthIn(max = 720.dp).fillMaxSize().testTag("chat.conversations.list"),
            ) {
                if (visible.isEmpty()) item(key = "conversations.empty", contentType = "empty") {
                    val unfiltered = search.isBlank() && !needsResponseOnly
                    NolaEmptyState(
                        icon = if (unfiltered) Icons.AutoMirrored.Filled.Chat else Icons.Filled.Search,
                        title = stringResource(if (unfiltered) R.string.conversations_empty_message else R.string.conversations_no_results),
                        action = if (unfiltered) ({ TextButton(onClick = onNewConversation) { Text(stringResource(R.string.chat_new_chat)) } }) else null,
                    )
                }
                if (partitioned.pinned.isNotEmpty()) {
                    item(key = "section.pinned", contentType = "section_header") {
                        Text(stringResource(R.string.conversations_section_pinned), style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = nolaPageGutter(), vertical = 6.dp).testTag("chat.conversations.section.pinned"))
                    }
                    conversationRows(partitioned.pinned, isPinned = true, isArchived = false)
                }
                if (groupByWorkspace && search.isBlank() && workspaceGroups.isNotEmpty()) {
                    workspaceGroups.forEach { group ->
                        val isCollapsed = group.key in collapsedWorkspaces
                        item(key = "section.workspace.${group.key}", contentType = "workspace_header") {
                            Row(
                                Modifier.fillMaxWidth().padding(top = 6.dp)
                                    .clickable { collapsedWorkspaces = if (isCollapsed) collapsedWorkspaces - group.key else collapsedWorkspaces + group.key }
                                    .padding(horizontal = nolaPageGutter(), vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Icon(if (isCollapsed) Icons.Filled.ExpandMore else Icons.Filled.ExpandLess, null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                                Icon(Icons.Filled.Folder, null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(15.dp))
                                Text(group.label, style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                    color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                Text(group.items.size.toString(), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                        if (!isCollapsed) conversationRows(group.items, isPinned = false, isArchived = false)
                    }
                } else {
                    if (partitioned.pinned.isNotEmpty() && partitioned.active.isNotEmpty()) {
                        item(key = "section.recent", contentType = "section_header") {
                            Text(stringResource(R.string.conversations_section_recent), style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(horizontal = nolaPageGutter(), vertical = 8.dp).testTag("chat.conversations.section.recent"))
                        }
                    }
                    conversationRows(partitioned.active, isPinned = false, isArchived = false)
                }
                if (partitioned.archived.isNotEmpty()) {
                    item(key = "section.archived", contentType = "archived_header") {
                        Row(
                            Modifier.fillMaxWidth().padding(top = 8.dp).clickable { archivedExpanded = !archivedExpanded }
                                .padding(horizontal = nolaPageGutter(), vertical = 10.dp).testTag("chat.conversations.archived.toggle"),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(stringResource(R.string.conversations_section_archived, partitioned.archived.size),
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold), color = MaterialTheme.colorScheme.onSurfaceVariant)
                            Icon(if (showArchivedItems) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore, null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                        }
                    }
                    if (showArchivedItems) conversationRows(partitioned.archived, isPinned = false, isArchived = true)
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ConversationListRow(
    conv: Conversation, isCurrent: Boolean, isPinned: Boolean, isArchived: Boolean, showDivider: Boolean,
    menuExpanded: Boolean, onOpenMenu: () -> Unit, onDismissMenu: () -> Unit, onSelect: () -> Unit,
    onLoadPreview: (String) -> Unit, onTogglePin: () -> Unit, onToggleArchive: () -> Unit,
    onRename: (String) -> Unit, onDelete: () -> Unit, live: ChatUiState?, draft: String,
    previewText: String, timeFmt: DateFormat, dayFmt: DateFormat,
) {
    LaunchedEffect(conv.id, conv.lastActiveAt) { onLoadPreview(conv.id) }
    val displayedTitle = ConversationTitlePresentationPolicy.displayTitle(conv.title, conv.id, stringResource(R.string.chat_new_chat))
    val isBusy = live?.processingState?.blocksInput == true
    val gutter = nolaPageGutter()
    val marker = MaterialTheme.colorScheme.onSurface
    val menuLabel = stringResource(R.string.conversation_more_options, displayedTitle)
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 64.dp).semantics { selected = isCurrent }
                .drawBehind {
                    if (isCurrent) {
                        val x = if (layoutDirection == LayoutDirection.Ltr) 6.dp.toPx() else size.width - 6.dp.toPx()
                        val half = 10.dp.toPx()
                        drawLine(marker, Offset(x, center.y - half), Offset(x, center.y + half), 2.5.dp.toPx())
                    }
                }
                .combinedClickable(onClick = onSelect, onLongClick = onOpenMenu)
                .testTag("chat.conversation.${conv.id}").padding(horizontal = gutter, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(displayedTitle, style = MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp, lineHeight = 22.sp,
                    fontWeight = if (isCurrent) FontWeight.SemiBold else FontWeight.Medium), maxLines = 1, overflow = TextOverflow.Ellipsis)
                val status = when {
                    draft.isNotBlank() -> stringResource(R.string.chat_draft)
                    live?.isWaitingForUser == true -> stringResource(R.string.conversations_waiting)
                    isBusy -> stringResource(R.string.conversations_running)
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
                    color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
            Spacer(Modifier.width(10.dp))
            Box {
                Column(
                    Modifier.widthIn(min = 48.dp).heightIn(min = 48.dp).clickable(role = Role.Button, onClick = onOpenMenu)
                        .semantics { contentDescription = menuLabel },
                    horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.SpaceBetween,
                ) {
                    if (conv.lastActiveAt > 0L) Text(
                        (if (DateUtils.isToday(conv.lastActiveAt)) timeFmt else dayFmt).format(Date(conv.lastActiveAt)),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 18.sp),
                        color = NolaColors.inkMuted, maxLines = 1,
                    )
                    Icon(Icons.Filled.MoreHoriz, null, Modifier.size(18.dp), tint = NolaColors.inkMuted)
                }
                DropdownMenu(expanded = menuExpanded, onDismissRequest = onDismissMenu) {
                    if (!isArchived) DropdownMenuItem(
                        text = { Text(stringResource(if (isPinned) R.string.conversation_unpin else R.string.conversation_pin)) },
                        onClick = { onDismissMenu(); onTogglePin() },
                    )
                    DropdownMenuItem(text = { Text(stringResource(R.string.chat_rename_conversation)) }, onClick = { onDismissMenu(); onRename(displayedTitle) })
                    DropdownMenuItem(
                        text = { Text(stringResource(if (isArchived) R.string.conversation_unarchive else R.string.conversation_archive)) },
                        onClick = { onDismissMenu(); onToggleArchive() },
                    )
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.common_delete), color = if (!isBusy) NolaColors.danger else NolaColors.danger.copy(alpha = 0.38f)) },
                        enabled = !isBusy, onClick = { onDismissMenu(); onDelete() },
                    )
                }
            }
        }
        if (showDivider) HorizontalDivider(Modifier.padding(horizontal = gutter), thickness = 0.5.dp, color = NolaColors.hairlineBorder)
    }
}

private val headingMarker = Regex("""(?m)^[ \t]*(?:#{1,6}|>|[-+*])[ \t]+""")
private val markdownLink = Regex(CorePresentationPolicy.excerptLinkPattern)
private val pairedMarkers = Regex("""(\*\*|`+|~~)(.+?)\1""")
private val excerptWhitespace = Regex("""\s+""")

private fun conversationExcerpt(message: String, formulaLabel: String): String =
    normalizeLatexForMarkwon(message.take(320), previewLabel = formulaLabel)
        .replace(headingMarker, "").replace(markdownLink, "$1")
        .replace(pairedMarkers, "$2").replace(excerptWhitespace, " ").trim()

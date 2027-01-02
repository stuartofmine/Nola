package com.nola.ui.screen.chat

import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import com.nola.data.local.LiveChat
import android.content.*
import android.text.format.DateUtils
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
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
import com.nola.data.local.*
import com.nola.data.remote.api.ComputerConversation
import com.nola.domain.model.*
import com.nola.ui.components.*
import com.nola.ui.theme.NolaIcons
import com.nola.ui.theme.nolaSurface
import dagger.hilt.android.EntryPointAccessors
import kotlinx.coroutines.*
import java.text.SimpleDateFormat
import java.util.*

@Composable
internal fun rememberConversationDirectoryPreferences(context: Context): ConversationDirectoryPreferences {
    val app = context.applicationContext
    return remember(app) {
        EntryPointAccessors.fromApplication(app, com.nola.data.local.CoreChangesEntryPoint::class.java)
            .applicationRuntime().directoryPreferences
    }
}

internal data class PartitionedConversations(val pinned: List<Conversation>, val active: List<Conversation>, val archived: List<Conversation>)
internal data class ConversationPreview(val text: String = "", val bookmarkHostId: String? = null)

internal fun partitionConversations(
    conversations: List<Conversation>,
    autoArchiveDays: Int = CorePresentationPolicy.autoArchiveDefault,
    currentConversationId: String? = null,
    nowMs: Long = System.currentTimeMillis(),
): PartitionedConversations {
    val (pinned, rest) = conversations.partition { it.shelf.pinned }
    val (archived, active) = rest.partition { it.shelf.isFiled(autoArchiveDays, it.id == currentConversationId, nowMs) }
    return PartitionedConversations(pinned, active, archived)
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
internal fun ConversationListScreen(
    conversations: List<Conversation>,
    directoryLoaded: Boolean,
    currentConversationId: String? = null,
    loadingConversationId: String? = null,
    onConversationSelected: (String) -> Unit,
    onNewConversation: () -> Unit,
    onConnectHost: (() -> Unit)? = null,
    onHandoff: (() -> Unit)? = null,
    handoffReleasing: Boolean = false,
    handoffReturned: Boolean = false,
    heldHandoff: HeldHandoffSummary? = null,
    onResumeHeldHandoff: () -> Unit = {},
    onReleaseHeldHandoff: () -> Unit = {},
    onDeleteConversation: (String) -> Unit,
    search: String,
    onSearchChange: (String) -> Unit,
    listState: LazyListState,
    previews: Map<String, ConversationPreview>,
    computerNames: Map<String, String>,
    draftFor: (String) -> String = { "" },
    activity: Map<String, ChatUiState>,
    experts: Map<String, List<String>> = emptyMap(),
    onLoadPreview: suspend (Conversation) -> Unit,
    error: String? = null,
    onRetry: () -> Unit = {},
    expertChildren: @Composable (Conversation) -> Unit = {},
    onRenameConversation: (String, String) -> Unit = { _, _ -> },
    onShelve: (String, ConversationShelf.Change) -> Unit = { _, _ -> },
    onCancelSelection: (() -> Unit)? = null,
    hostDirectory: ComputerDirectory? = null,
    hostComputers: List<ComputerSource> = emptyList(),
    hostLoading: Boolean = false,
    hostError: String? = null,
    selectedHostId: String? = null,
    onSelectHostComputer: (String) -> Unit = {},
    onRefreshHostDirectory: () -> Unit = {},
    onLoadEarlierHostConversations: (() -> Unit)? = null,
    onHostConversationSelected: (ComputerDirectory, ComputerConversation) -> Unit = { _, _ -> },
) {
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var deleteTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var menuTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameDraft by rememberSaveable { mutableStateOf("") }
    var needsResponseOnly by rememberSaveable { mutableStateOf(false) }
    var filterExpanded by remember { mutableStateOf(false) }
    val showControls = conversations.isNotEmpty() || hostDirectory?.conversations?.isNotEmpty() == true || search.isNotEmpty() || needsResponseOnly
    val coreLive by com.nola.data.local.coreChanges().live.collectAsState()
    fun waiting(id: String) = activity[id]?.isWaitingForUser == true || coreLive[id]?.waiting == true
    val waitingCount = conversations.count { waiting(it.id) }
    var archivedExpanded by rememberSaveable { mutableStateOf(false) }
    val context = LocalContext.current
    val directory = rememberConversationDirectoryPreferences(context)
    val snapshot by directory.settings.collectAsState()
    val autoArchiveDays = snapshot?.days ?: CorePresentationPolicy.autoArchiveDefault
    var archiveFailed by remember { mutableStateOf(false) }
    var archiveRetry by remember { mutableIntStateOf(0) }
    LaunchedEffect(directory, archiveRetry) {
        try {
            directory.refresh()
            archiveFailed = false
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { archiveFailed = true }
    }
    val deleteTarget = deleteTargetId?.let { id -> conversations.firstOrNull { it.id == id } }
    val listTime = rememberListTime()

    renameTargetId?.let { targetId ->
        NolaAlertDialog(
            modifier = Modifier.dismissImeOnBlankTap(),
            onDismissRequest = { renameTargetId = null },
            title = { Text(stringResource(R.string.chat_rename_conversation)) },
            text = { NolaTextField(renameDraft, { renameDraft = it }, singleLine = true, label = { Text(stringResource(R.string.chat_conversation_title_hint)) }, modifier = Modifier.fillMaxWidth()) },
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

    Scaffold(
        containerColor = if (NolaColors.isDark) Color.Black else MaterialTheme.colorScheme.background,
        modifier = Modifier.fillMaxSize(),
        contentWindowInsets = WindowInsets(0),
        snackbarHost = {
            // Returning a conversation is transient feedback. Keep the list in
            // place and announce it without inserting or removing a header row.
            AnimatedVisibility(
                visible = handoffReturned,
                enter = fadeIn(nolaTween(NolaMotion.base)) + slideInVertically { it / 3 },
                exit = fadeOut(nolaTween(NolaMotion.fast)) + slideOutVertically { it / 3 },
            ) {
                Snackbar(
                    modifier = Modifier.padding(nolaPageGutter()).semantics { liveRegion = LiveRegionMode.Polite },
                    shape = MaterialTheme.shapes.large,
                ) { Text(stringResource(R.string.handoff_release_hint)) }
            }
        },
        topBar = {
            NolaRootPageTitle(stringResource(R.string.conversations_title), Modifier.padding(horizontal = nolaPageGutter())) {
                val actionTarget = Modifier.size(NolaSize.rowCompact, NolaSize.rowStandard)
                if (showControls) {
                    Box {
                        IconButton(
                            onClick = { focusManager.clearFocus(); filterExpanded = true },
                            modifier = actionTarget.testTag("chat.conversations.filter").semantics { selected = needsResponseOnly },
                        ) { Icon(NolaIcons.Filter, stringResource(R.string.conversations_filter), Modifier.size(21.dp)) }
                        NolaMenu(expanded = filterExpanded, onDismissRequest = { filterExpanded = false }) {
                            val waiting = stringResource(R.string.conversations_waiting)
                            listOf(stringResource(R.string.activity_all), if (waitingCount > 0) "$waiting ($waitingCount)" else waiting).forEachIndexed { index, label ->
                                val waitingOnly = index == 1
                                DropdownMenuItem(
                                    text = { Text(label) },
                                    trailingIcon = { if (waitingOnly == needsResponseOnly) Icon(NolaIcons.Check, null) },
                                    onClick = { needsResponseOnly = waitingOnly; filterExpanded = false },
                                )
                            }
                        }
                    }
                }
                if (onHandoff != null) {
                    val label = stringResource(if (handoffReleasing) R.string.handoff_releasing else R.string.handoff_directory)
                    NolaIconButton(
                        label = label, enabled = !handoffReleasing, onClick = onConnectHost ?: onHandoff,
                        modifier = actionTarget.testTag("chat.handoff.choose").semantics { contentDescription = label },
                    ) {
                        if (handoffReleasing) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        else Icon(painterResource(R.drawable.nola_host), null, Modifier.size(21.dp))
                    }
                }
                if (onCancelSelection != null) {
                    TextButton(onClick = onCancelSelection, modifier = Modifier.testTag("chat.conversations.cancelSelection")) {
                        Text(stringResource(R.string.common_cancel))
                    }
                } else {
                    IconButton(onClick = onNewConversation, modifier = actionTarget.testTag("chat.conversations.new")) {
                        Icon(painterResource(R.drawable.nola_edit), stringResource(R.string.chat_new_chat))
                    }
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
            if (archiveFailed) {
                Text(stringResource(R.string.settings_preference_read_failed),
                    Modifier.padding(horizontal = nolaPageGutter(), vertical = 8.dp), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = { archiveRetry++ }) { Text(stringResource(R.string.common_retry)) }
            }
            if (error != null) {
                Text(error, Modifier.padding(horizontal = nolaPageGutter(), vertical = 8.dp), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = onRetry) { Text(stringResource(R.string.common_retry)) }
            }
            if (needsResponseOnly) Box(Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(horizontal = nolaPageGutter())) {
                TextButton(onClick = { needsResponseOnly = false }, modifier = Modifier.testTag("chat.conversations.filter.clear")) {
                    Icon(NolaIcons.Close, stringResource(R.string.notifications_reset_filters), Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text(stringResource(R.string.conversations_waiting))
                }
            }
            val query = search.trim()
            val localIds = remember(conversations) { conversations.mapTo(mutableSetOf()) { it.id.lowercase() } }
            val heldLocalId = heldHandoff?.localConversationId?.lowercase()
            val heldRemoteId = heldHandoff?.remoteConversationId?.lowercase()
            val visibleHostRows = remember(hostDirectory, query, needsResponseOnly, localIds, heldRemoteId) {
                if (needsResponseOnly) emptyList()
                else hostDirectory?.conversations.orEmpty().filter { row ->
                    val normalized = row.id.lowercase()
                    normalized !in localIds && normalized != heldRemoteId && (query.isEmpty() || row.matches(query))
                }
            }
            val showHostSection = !needsResponseOnly && (hostDirectory != null || hostComputers.isNotEmpty() || hostError != null) &&
                (query.isEmpty() || visibleHostRows.isNotEmpty() || hostError != null || hostDirectory?.nextOffset != null ||
                    hostComputers.size > 1)
            val visible = (if (!needsResponseOnly && query.isEmpty()) conversations else conversations.filter {
                (!needsResponseOnly || waiting(it.id)) &&
                    (query.isEmpty() || it.title.orEmpty().contains(query, true) || previews[it.id]?.text.orEmpty().contains(query, true) ||
                        draftFor(it.id).contains(query, true) || previews[it.id]?.bookmarkHostId?.let(computerNames::get)?.contains(query, true) == true)
            }).filterNot { heldLocalId != null && it.id.lowercase() == heldLocalId }
            val partitioned = remember(visible, autoArchiveDays, currentConversationId) {
                partitionConversations(visible, autoArchiveDays, currentConversationId)
            }
            val showArchivedItems = archivedExpanded || search.isNotBlank()
            fun LazyListScope.conversationRows(list: List<Conversation>, isPinned: Boolean, isArchived: Boolean) {
                items(list, key = { it.id }, contentType = { "conversation_row" }) { conv ->
                    val preview = previews[conv.id]
                    val computer = preview?.bookmarkHostId?.let { id ->
                        computerNames[id] ?: (stringResource(R.string.models_web_host) + " · " + id.takeLast(6))
                    }
                    ConversationListRow(
                        conv = conv, isCurrent = conv.id == currentConversationId,
                        loading = conv.id == loadingConversationId,
                        isPinned = isPinned, isArchived = isArchived, showDivider = conv.id != list.lastOrNull()?.id,
                        menuExpanded = menuTargetId == conv.id, onOpenMenu = { menuTargetId = conv.id }, onDismissMenu = { menuTargetId = null },
                        onSelect = { onConversationSelected(conv.id) }, onLoadPreview = onLoadPreview,
                        onTogglePin = { onShelve(conv.id, ConversationShelf.Change.pinned(!isPinned)) },
                        onToggleArchive = { onShelve(conv.id, ConversationShelf.Change.archived(!isArchived)) },
                        onRename = { renameTargetId = conv.id; renameDraft = it }, onDelete = { deleteTargetId = conv.id },
                        live = activity[conv.id], coreLive = coreLive[conv.id], draft = draftFor(conv.id), previewText = preview?.text.orEmpty(), computer = computer,
                        listTime = listTime,
                    )
                }
            }
            // An empty directory is a page state. A zero-height loading item can
            // disappear before its delay finishes and leave no visible controls.
            val hostControls = showHostSection && (hostError != null || hostDirectory?.nextOffset != null || hostComputers.size > 1)
            if (heldHandoff == null && visible.isEmpty() && visibleHostRows.isEmpty() && !hostLoading && error == null && !hostControls) {
                if (!directoryLoaded) {
                    var showProgress by remember { mutableStateOf(false) }
                    LaunchedEffect(Unit) { delay(300); showProgress = true }
                    if (showProgress) Box(Modifier.fillMaxWidth().padding(vertical = 32.dp), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                    }
                } else {
                    val unfiltered = search.isBlank() && !needsResponseOnly
                    Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = BiasAlignment(0f, -1f / 3f)) {
                        NolaEmptyState(
                            icon = if (unfiltered) NolaIcons.Chat else NolaIcons.Search,
                            modifier = Modifier.widthIn(max = 720.dp).verticalScroll(rememberScrollState())
                                .testTag("chat.conversations.empty"),
                            title = stringResource(when {
                                !unfiltered -> R.string.conversations_no_results
                                onCancelSelection != null -> R.string.chat_no_saved_conversation
                                else -> R.string.conversations_empty_message
                            }),
                            message = if (unfiltered && onCancelSelection == null) {
                                stringResource(R.string.conversations_empty_hint)
                            } else null,
                            action = if (unfiltered) ({
                                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                    if (onCancelSelection != null) {
                                        TextButton(onClick = onCancelSelection) { Text(stringResource(R.string.common_back)) }
                                    } else {
                                        NolaEmptyAction(stringResource(R.string.chat_new_chat), painterResource(R.drawable.nola_edit), onNewConversation)
                                    }
                                    if (onConnectHost != null && onHandoff == null) {
                                        OutlinedButton(onClick = onConnectHost, modifier = Modifier.testTag("chat.empty.connectHost")) {
                                            Icon(NolaIcons.Scan, null, Modifier.size(18.dp))
                                            Spacer(Modifier.width(8.dp))
                                            Text(stringResource(R.string.chat_setup_host))
                                        }
                                    }
                                }
                            }) else ({
                                Button(
                                    onClick = {
                                        focusManager.clearFocus()
                                        keyboard?.hide()
                                        needsResponseOnly = false
                                        onSearchChange("")
                                    },
                                    modifier = Modifier.testTag("chat.conversations.reset"),
                                    colors = nolaPrimaryButtonColors(), elevation = nolaFlatButtonElevation(),
                                ) {
                                    Text(stringResource(if (needsResponseOnly) R.string.notifications_reset_filters else R.string.notifications_clear_search))
                                }
                            }),
                        )
                    }
                }
            } else LazyColumn(
                state = listState, contentPadding = PaddingValues(bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(0.dp),
                modifier = Modifier.widthIn(max = 720.dp).fillMaxSize().testTag("chat.conversations.list"),
            ) {
                // Keep the top stable when local rows arrive above a Host section.
                // Once the reader scrolls past the gutter, the visible row owns the anchor.
                item(key = "directory.top", contentType = "gutter") { Spacer(Modifier.height(6.dp)) }
                if (heldHandoff != null) {
                    item(key = "section.handoff.header", contentType = "section_header") {
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = nolaPageGutter(), vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Box(Modifier.size(7.dp).background(NolaColors.success, CircleShape))
                            Text(
                                stringResource(R.string.handoff_here),
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                color = NolaColors.success,
                            )
                        }
                    }
                    item(key = "section.handoff.card", contentType = "active_handoff_card") {
                        val heldTitle = heldHandoff.title.ifBlank { stringResource(R.string.handoff_untitled) }
                        val heldDraft = draftFor(heldHandoff.localConversationId).trim()
                        val heldLive = activity[heldHandoff.localConversationId]
                        val heldRunning = heldLive?.processingState?.blocksInput == true && !heldLive.isReadingHistory
                        val heldSubtitle = when {
                            handoffReleasing -> stringResource(R.string.handoff_releasing)
                            heldDraft.isNotEmpty() -> stringResource(R.string.chat_draft) + " · " + heldDraft
                            heldRunning -> heldHandoff.computerName + " · " + stringResource(R.string.conversations_running)
                            else -> heldHandoff.computerName
                        }
                        Surface(
                            modifier = Modifier.fillMaxWidth()
                                .padding(horizontal = nolaPageGutter(), vertical = 4.dp)
                                .testTag("chat.handoff.active.card"),
                            shape = RoundedCornerShape(NolaRadius.card),
                            color = MaterialTheme.colorScheme.surface,
                            border = BorderStroke(1.dp, NolaColors.success.copy(alpha = 0.30f)),
                        ) {
                            Row(
                                Modifier.fillMaxWidth()
                                    .clickable(enabled = !handoffReleasing, role = Role.Button, onClick = onResumeHeldHandoff)
                                    .padding(start = 14.dp, end = 8.dp, top = 10.dp, bottom = 10.dp)
                                    .testTag("chat.handoff.active.resume"),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Box(
                                    Modifier.size(38.dp).background(NolaColors.success.copy(alpha = 0.14f), CircleShape),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(NolaIcons.Host, null, Modifier.size(19.dp), tint = NolaColors.success)
                                }
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                        Box(Modifier.size(7.dp).background(NolaColors.success, CircleShape))
                                        Text(
                                            heldTitle,
                                            style = MaterialTheme.typography.bodyLarge.copy(fontSize = 15.5.sp, fontWeight = FontWeight.SemiBold),
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                    Text(
                                        heldSubtitle,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                                FilledTonalButton(
                                    onClick = onReleaseHeldHandoff,
                                    enabled = !handoffReleasing,
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                                    modifier = Modifier.heightIn(min = 36.dp).testTag("chat.handoff.list.release"),
                                ) {
                                    if (handoffReleasing) {
                                        CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                                    } else {
                                        Text(stringResource(R.string.handoff_return), style = MaterialTheme.typography.labelMedium)
                                    }
                                }
                            }
                        }
                    }
                }
                if (partitioned.pinned.isNotEmpty()) {
                    item(key = "section.pinned", contentType = "section_header") {
                        NolaSectionTitle(
                            title = stringResource(R.string.conversations_section_pinned),
                            modifier = Modifier.padding(horizontal = nolaPageGutter()).testTag("chat.conversations.section.pinned"),
                        )
                    }
                    conversationRows(partitioned.pinned, isPinned = true, isArchived = false)
                }
                if ((partitioned.pinned.isNotEmpty() || showHostSection) && partitioned.active.isNotEmpty()) {
                    item(key = "section.recent", contentType = "section_header") {
                        NolaSectionTitle(
                            title = stringResource(R.string.conversations_section_recent),
                            modifier = Modifier.padding(horizontal = nolaPageGutter()).testTag("chat.conversations.section.recent"),
                        )
                    }
                }
                conversationRows(partitioned.active, isPinned = false, isArchived = false)
                if (showHostSection) {
                    item(key = "section.host", contentType = "host_section_header") {
                        var switchExpanded by remember { mutableStateOf(false) }
                        val displayedHost = hostDirectory?.source?.hostId ?: selectedHostId
                        val hostLabel = hostDirectory?.displayName
                            ?: hostComputers.firstOrNull { it.hostId == displayedHost }?.name
                            ?: hostComputers.firstOrNull()?.name
                            ?: stringResource(R.string.handoff_directory)
                        Row(
                            Modifier.fillMaxWidth().padding(start = nolaPageGutter(), end = nolaPageGutter(), top = 14.dp, bottom = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(NolaIcons.Host, null, Modifier.size(15.dp), tint = NolaColors.success)
                            Text(
                                hostLabel,
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            if (hostComputers.size > 1) {
                                Box {
                                    TextButton(
                                        onClick = { switchExpanded = true },
                                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                                        modifier = Modifier.heightIn(min = 32.dp),
                                    ) {
                                        Text(stringResource(R.string.handoff_switch_host), style = MaterialTheme.typography.labelMedium)
                                    }
                                    NolaMenu(expanded = switchExpanded, onDismissRequest = { switchExpanded = false }) {
                                        hostComputers.forEach { source ->
                                            val selected = source.hostId == displayedHost
                                            DropdownMenuItem(
                                                text = { Text(source.name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                                leadingIcon = { Icon(if (selected) NolaIcons.Check else NolaIcons.Host, null, Modifier.size(16.dp)) },
                                                onClick = { switchExpanded = false; onSelectHostComputer(source.hostId) },
                                            )
                                        }
                                    }
                                }
                            }
                            if (hostLoading) {
                                CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 1.8.dp)
                            } else {
                                IconButton(
                                    onClick = onRefreshHostDirectory,
                                    modifier = Modifier.size(32.dp),
                                ) {
                                    Icon(NolaIcons.Refresh, stringResource(R.string.common_refresh), Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            }
                        }
                    }
                    if (!hostError.isNullOrBlank()) {
                        item(key = "section.host.error", contentType = "host_error") {
                            Row(
                                Modifier.fillMaxWidth().padding(horizontal = nolaPageGutter(), vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text(hostError, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
                                TextButton(onClick = onRefreshHostDirectory, enabled = !hostLoading) {
                                    Text(stringResource(R.string.common_retry))
                                }
                            }
                        }
                    }
                    val activeDir = hostDirectory
                    if (activeDir != null) {
                        if (visibleHostRows.isEmpty() && hostError == null && !hostLoading) {
                            item(key = "section.host.empty") {
                                Text(stringResource(if (query.isEmpty()) R.string.handoff_no_chats else R.string.handoff_empty),
                                    Modifier.padding(horizontal = nolaPageGutter(), vertical = 12.dp), style = MaterialTheme.typography.bodyMedium)
                            }
                        }
                        items(visibleHostRows, key = { "host:" + it.id }, contentType = { "host_conversation_row" }) { row ->
                            HostConversationListRow(
                                row = row,
                                computerName = activeDir.displayName,
                                releasing = handoffReleasing,
                                showDivider = row.id != visibleHostRows.lastOrNull()?.id,
                                listTime = listTime,
                                onSelect = { onHostConversationSelected(activeDir, row) },
                            )
                        }
                        if (activeDir.nextOffset != null && onLoadEarlierHostConversations != null) {
                            item(key = "section.host.earlier", contentType = "host_earlier") {
                                TextButton(
                                    onClick = onLoadEarlierHostConversations,
                                    enabled = !hostLoading,
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = nolaPageGutter()),
                                ) {
                                    Text(stringResource(R.string.handoff_load_earlier))
                                }
                            }
                        }
                    }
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
                            Icon(if (showArchivedItems) NolaIcons.ChevronUp else NolaIcons.ChevronDown, null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                        }
                    }
                    if (showArchivedItems) conversationRows(partitioned.archived, isPinned = false, isArchived = true)
                }
            }
        }
    }
}

/** The time today, then the day. The year follows after 300 days, when the day alone is no longer clear. */
@Composable
private fun rememberListTime(): (Long) -> String {
    val context = LocalContext.current
    val locale = LocalConfiguration.current.locales[0]
    return remember(context, locale) {
        fun format(skeleton: String) = SimpleDateFormat(android.text.format.DateFormat.getBestDateTimePattern(locale, skeleton), locale)
        val time = android.text.format.DateFormat.getTimeFormat(context)
        val day = format("MMMd"); val older = format("yMMMd");
        { at ->
            val date = Date(at)
            when {
                DateUtils.isToday(at) -> time.format(date)
                System.currentTimeMillis() - at < 300 * DateUtils.DAY_IN_MILLIS -> day.format(date)
                else -> older.format(date)
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ConversationListRow(
    conv: Conversation, isCurrent: Boolean, loading: Boolean, isPinned: Boolean, isArchived: Boolean, showDivider: Boolean,
    menuExpanded: Boolean, onOpenMenu: () -> Unit, onDismissMenu: () -> Unit, onSelect: () -> Unit,
    onLoadPreview: suspend (Conversation) -> Unit, onTogglePin: () -> Unit, onToggleArchive: () -> Unit,
    onRename: (String) -> Unit, onDelete: () -> Unit, live: ChatUiState?, coreLive: LiveChat?, draft: String,
    previewText: String, computer: String?, listTime: (Long) -> String,
) {
    LaunchedEffect(conv.id, conv.lastActiveAt, conv.executionHostBinding) { onLoadPreview(conv) }
    val displayedTitle = ConversationTitlePresentationPolicy.displayTitle(conv.title, conv.id, stringResource(R.string.chat_new_chat))
    val isBusy = live?.processingState?.blocksInput == true && !live.isReadingHistory
    val gutter = nolaPageGutter()
    val marker = MaterialTheme.colorScheme.onSurface
    val loadingLabel = if (loading) stringResource(R.string.chat_loading_conversation) else null
    // Only the tapped row redraws. Neither its preview nor its geometry
    // changes while waiting for a slow transcript to open.
    val markerAlpha = if (loading) {
        rememberInfiniteTransition(label = "opening-conversation").animateFloat(
            1f, 0.35f, infiniteRepeatable(tween(NolaMotion.slow * 2), RepeatMode.Reverse),
            label = "selection-opacity",
        )
    } else null
    val isDark = NolaColors.isDark
    val rowBg = if (isCurrent) {
        if (isDark) Color.White.copy(alpha = 0.06f) else Color.Black.copy(alpha = 0.04f)
    } else {
        Color.Transparent
    }
    val menuLabel = stringResource(R.string.conversation_more_options, displayedTitle)
    Column(Modifier.fillMaxWidth().background(rowBg)) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 64.dp).semantics {
                selected = isCurrent
                if (loadingLabel != null) stateDescription = loadingLabel
            }
                .drawBehind {
                    if (loading) {
                        val x = if (layoutDirection == LayoutDirection.Ltr) 6.dp.toPx() else size.width - 6.dp.toPx()
                        val half = 10.dp.toPx()
                        drawLine(marker, Offset(x, center.y - half), Offset(x, center.y + half),
                            strokeWidth = 2.5.dp.toPx(), alpha = markerAlpha?.value ?: 1f)
                    }
                }
                .combinedClickable(onClick = onSelect, onLongClickLabel = menuLabel, onLongClick = onOpenMenu)
                .testTag("chat.conversation.${conv.id}").padding(horizontal = gutter, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val botName = conv.botName?.trim()?.takeIf { it.isNotEmpty() }
            if (!conv.botId.isNullOrBlank() && botName != null) {
                NolaBotAvatarBadge(
                    name = botName,
                    avatarColor = conv.botAvatarColor,
                    avatarImage = conv.botAvatarImage,
                    size = 38.dp,
                )
                Spacer(Modifier.width(12.dp))
            }
            val rowTitle = if (!conv.botId.isNullOrBlank() && botName != null) {
                val cleanTitle = displayedTitle.trim()
                if (cleanTitle.isEmpty() || cleanTitle.equals(botName, ignoreCase = true) || cleanTitle == stringResource(R.string.chat_new_chat)) {
                    botName
                } else {
                    "$botName · $cleanTitle"
                }
            } else {
                displayedTitle
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(rowTitle, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp, lineHeight = 22.sp,
                        fontWeight = if (isCurrent) FontWeight.SemiBold else FontWeight.Medium), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Box {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            if (isPinned) Icon(NolaIcons.Pin, null, Modifier.size(14.dp), tint = NolaColors.inkMuted)
                            if (conv.lastActiveAt > 0L) Text(
                                listTime(conv.lastActiveAt),
                                style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 18.sp),
                                color = NolaColors.inkMuted, maxLines = 1,
                            )
                        }
                        NolaMenu(expanded = menuExpanded, onDismissRequest = onDismissMenu) {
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
                // Core says what a chat does. Only a chat on another computer is known to this app alone.
                val working = coreLive.takeIf { draft.isBlank() }
                val status = when {
                    draft.isNotBlank() -> stringResource(R.string.chat_draft)
                    live?.isWaitingForUser == true -> stringResource(R.string.conversations_waiting)
                    isBusy -> stringResource(R.string.conversations_running)
                    else -> null
                }
                val preview = when {
                    draft.isNotBlank() -> draft.lineSequence().firstOrNull { it.isNotBlank() }.orEmpty()
                    computer != null -> ""
                    else -> previewText
                }
                if (working != null) LiveChatLine(working)
                else if (status != null || computer == null) Text(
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
                if (computer != null) Text(
                    stringResource(R.string.handoff_source, computer), Modifier.testTag("chat.bookmark.source"),
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (showDivider) HorizontalDivider(Modifier.padding(horizontal = gutter), thickness = 0.5.dp, color = NolaColors.hairlineBorder)
    }
}

/** Takes the place of a preview line while a conversation works or waits. */
@Composable
internal fun LiveChatLine(chat: LiveChat) {
    val tint = if (chat.waiting) NolaColors.warning else MaterialTheme.colorScheme.onSurfaceVariant
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.size(7.dp).background(dispatchTone(if (chat.waiting) "waiting" else "active"), CircleShape))
        Text(chat.text, style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp, lineHeight = 20.sp),
            color = tint, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun HostConversationListRow(
    row: ComputerConversation,
    computerName: String,
    releasing: Boolean,
    showDivider: Boolean,
    listTime: (Long) -> String,
    onSelect: () -> Unit,
) {
    val gutter = nolaPageGutter()
    val title = row.title.ifBlank { stringResource(R.string.handoff_untitled) }
    val subtitle = when {
        row.locked -> stringResource(R.string.handoff_busy)
        else -> listOfNotNull(row.bot.takeIf { it.isNotBlank() }, row.project.takeIf { it.isNotBlank() })
            .joinToString(" · ")
            .ifBlank { computerName }
    }
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 64.dp)
                .clickable(enabled = !row.locked && !releasing, role = Role.Button, onClick = onSelect)
                .testTag("chat.conversations.host." + row.id)
                .padding(horizontal = gutter, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (row.locked) {
                        Icon(NolaIcons.Lock, null, Modifier.size(14.dp), tint = NolaColors.warning)
                    }
                    Text(
                        title, Modifier.weight(1f),
                        style = MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.Medium),
                        color = if (row.locked) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (row.updatedAt > 0L) Text(
                        listTime(row.updatedAt), Modifier.padding(start = 4.dp),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 18.sp),
                        color = NolaColors.inkMuted, maxLines = 1,
                    )
                }
                if (row.live != null) LiveChatLine(row.live)
                else Text(
                    subtitle,
                    style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp, lineHeight = 20.sp),
                    color = if (row.locked) NolaColors.warning else MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (showDivider) HorizontalDivider(Modifier.padding(horizontal = gutter), thickness = 0.5.dp, color = NolaColors.hairlineBorder)
    }
}

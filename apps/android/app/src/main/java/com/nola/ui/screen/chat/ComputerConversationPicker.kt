// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.ui.components.NolaMenu
import com.nola.ui.components.NolaRadius
import androidx.activity.compose.BackHandler
import androidx.compose.animation.Crossfade
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.remote.api.ComputerConversation
import com.nola.data.remote.api.WebHostStatusException
import com.nola.ui.components.NolaActionButton
import com.nola.ui.components.NolaListSearch
import com.nola.ui.components.NolaModalBottomSheet
import com.nola.ui.components.NolaMotion
import com.nola.ui.components.nolaTween
import com.nola.ui.theme.NolaIcons
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

@Composable
internal fun ComputerChatsEntry(onClick: () -> Unit, modifier: Modifier = Modifier) {
    Surface(
        onClick = onClick, modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(NolaRadius.panel), color = MaterialTheme.colorScheme.surfaceContainer,
    ) {
        Row(
            Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(NolaIcons.Host, null, tint = MaterialTheme.colorScheme.primary)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(stringResource(R.string.handoff_directory), style = MaterialTheme.typography.titleSmall)
                Text(stringResource(R.string.handoff_directory_hint), style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            com.nola.ui.components.NolaPageChevron()
        }
    }
}

internal fun Exception.directoryError(): Int {
    val response = this as? WebHostStatusException
    return when {
        response?.errorCode in setOf("host_identity_mismatch", "source_store_epoch_mismatch") ->
            R.string.handoff_source_changed
        response?.statusCode == 404 -> R.string.handoff_unsupported
        response?.errorCode == "conversation_locked" -> R.string.handoff_locked
        response?.errorCode == "conversation_busy" -> R.string.handoff_busy
        else -> R.string.handoff_unavailable
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ComputerConversationPicker(
    chat: ChatViewModel, dismiss: () -> Unit, connect: () -> Unit, manage: () -> Unit,
    preferredHost: String? = null, opening: Boolean = false,
    initialSelection: Pair<ComputerDirectory, ComputerConversation>? = null, open: (String) -> Unit,
) {
    val actions = chat.continuity
    val scope = rememberCoroutineScope()
    val releasing by actions.releasing.collectAsStateWithLifecycle()
    var directory by remember { mutableStateOf(initialSelection?.first) }
    var computers by remember { mutableStateOf(emptyList<ComputerSource>()) }
    var selectedHost by remember { mutableStateOf(preferredHost) }
    var reading by remember { mutableStateOf<Job?>(null) }
    var query by remember { mutableStateOf("") }
    var selection by remember { mutableStateOf(initialSelection?.second) }
    var loading by remember { mutableStateOf(false) }
    var submitting by remember { mutableStateOf(false) }
    var failure by remember { mutableIntStateOf(0) }
    // Reset a new search without synchronously remeasuring the sheet as its IME
    // insets change. Loading another page keeps this exact viewport.
    val scroll = remember(selectedHost, query) { LazyListState() }
    val locale = LocalConfiguration.current.locales[0]
    val format = remember(locale) { DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT, locale) }

    fun load(older: ComputerDirectory? = null, target: String? = selectedHost, retry: Boolean = false) {
        if (submitting || selection != null) return
        reading?.cancel()
        if (target != selectedHost) {
            query = ""
            directory = null
            selection = null
            selectedHost = target
        }
        loading = true
        failure = 0
        reading = scope.launch {
            try {
                val source = if (older != null) older.source else {
                    val available = actions.computers()
                    ensureActive()
                    computers = available
                    if (target == null) available.firstOrNull()
                    else available.singleOrNull { it.hostId == target }
                        ?: throw WebHostStatusException(409, "host_identity_mismatch")
                }
                if (source != null) selectedHost = source.hostId
                val next = source?.let { actions.directory(it, older, retry = retry) }
                ensureActive()
                directory = next
                loading = false
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                ensureActive()
                failure = error.directoryError()
                if (older == null || failure == R.string.handoff_source_changed) directory = null
            } finally {
                if (isActive) loading = false
            }
        }
    }
    fun inspect(source: ComputerDirectory, row: ComputerConversation) {
        // Inspecting a row never acquires a lease. A background refresh must
        // not disable the retained rows or replace the user's confirmation.
        val current = directory ?: return
        if (selection != null || source.source.hostId != selectedHost || current.source.hostId != selectedHost ||
            current.source.profileId != source.source.profileId || current.source.address != source.source.address ||
            current.source.pin != source.source.pin || current.storeEpoch != source.storeEpoch) return
        val available = current.conversations.firstOrNull { it.id == row.id && !it.locked } ?: return
        reading?.cancel()
        reading = null
        loading = false
        selection = available
    }
    LaunchedEffect(actions) { load() }
    val page = directory
    val errorMessage = failure.takeIf { it != 0 }?.let { stringResource(it) }
    val rows = remember(page, query) {
        val search = query.trim()
        page?.conversations.orEmpty().filter { it.matches(search) }
    }
    val duplicates = remember(page) {
        page?.conversations.orEmpty().groupingBy { it.title }.eachCount().filterValues { it > 1 }.keys
    }
    fun acquire(source: ComputerDirectory, row: ComputerConversation) {
        if (submitting || opening || releasing || source !== directory || row !== selection || source.source.hostId != selectedHost) return
        submitting = true
        scope.launch {
            try {
                open(chat.acquireComputerConversation(source, row))
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                // A failed acquisition requires fresh selection and consent.
                selection = null
                directory = null
                failure = error.directoryError()
            } finally {
                submitting = false
            }
        }
    }

    val sheetState = rememberModalBottomSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { it != SheetValue.Hidden || !submitting },
    )
    NolaModalBottomSheet(
        onDismissRequest = { if (!submitting) dismiss() },
        modifier = Modifier.testTag("chat.handoff.picker"), sheetState = sheetState,
    ) {
        // Keep one sheet anchor during IME dismissal. Replacing a tall directory
        // with a shorter confirmation moves the controls under a user's finger.
        Crossfade(
            targetState = selection,
            modifier = Modifier.fillMaxWidth().fillMaxHeight(.9f).navigationBarsPadding().imePadding()
                .padding(horizontal = 20.dp),
            animationSpec = nolaTween(NolaMotion.controlState),
            label = "computer-chat-selection",
        ) { selected ->
            if (selected != null && page != null) {
                // Stay in the sheet's window: opening a second window during an
                // IME transition can leave its confirmation behind the keyboard.
                key(page.source.hostId, page.storeEpoch, selected.id) {
                    ComputerHandoffConfirmation(
                        page.displayName, selected, format,
                        submitting, releasing, opening,
                        onCancel = {
                            if (!submitting) {
                                if (opening || initialSelection != null) dismiss() else selection = null
                            }
                        },
                        onConfirm = { acquire(page, selected) },
                    )
                }
            } else {
                // The modal's window owns the search editor. Clearing focus on the
                // activity leaves the keyboard over the lower search results.
                val focus = LocalFocusManager.current
                val keyboard = LocalSoftwareKeyboardController.current
                fun finishSearch() {
                    focus.clearFocus(force = true)
                    keyboard?.hide()
                }
                Column(Modifier.fillMaxSize()) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(stringResource(R.string.handoff_directory), Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                        IconButton({ finishSearch(); load(retry = true) }, enabled = !loading && !submitting, modifier = Modifier.testTag("chat.handoff.refresh")) {
                            Icon(NolaIcons.Refresh, stringResource(R.string.common_refresh))
                        }
                        IconButton(dismiss, enabled = !submitting, modifier = Modifier.testTag("chat.handoff.close")) {
                            Icon(NolaIcons.Close, stringResource(R.string.common_dismiss))
                        }
                    }
                    val sourceName = page?.displayName ?: computers.firstOrNull { it.hostId == selectedHost }?.name
                    if (sourceName != null || computers.isNotEmpty()) {
                        ComputerSourceRow(computers, selectedHost, sourceName, manage) { host ->
                            finishSearch()
                            load(target = host, retry = true)
                        }
                    }
                    if (page != null && (page.conversations.isNotEmpty() || page.nextOffset != null)) {
                        NolaListSearch(query, stringResource(R.string.handoff_search), { query = it },
                            ::finishSearch, { query = "" }, Modifier.testTag("chat.handoff.search"))
                    }
                    if (loading) LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 8.dp))
                    LazyColumn(Modifier.fillMaxWidth().weight(1f).testTag("chat.handoff.list"), state = scroll,
                        contentPadding = PaddingValues(bottom = 16.dp)) {
                        if (page != null) {
                            if (rows.isEmpty() && failure == 0) item("empty") {
                                Text(stringResource(if (query.isBlank()) R.string.handoff_no_chats else R.string.handoff_empty),
                                    style = MaterialTheme.typography.bodyLarge, modifier = Modifier.padding(vertical = 20.dp))
                            }
                            items(rows, key = { "row:" + it.id }) { row ->
                                ComputerChatRow(row, format, row.title in duplicates) {
                                    finishSearch()
                                    inspect(page, row)
                                }
                                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                            }
                            if (page.nextOffset != null && failure == 0) item("earlier") {
                                TextButton({ load(page) }, Modifier.fillMaxWidth().testTag("chat.handoff.earlier"), enabled = !loading) {
                                    if (loading) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                                    else Text(stringResource(R.string.handoff_load_earlier))
                                }
                            }
                        }
                        if (errorMessage != null) item("failed") {
                            Text(errorMessage, Modifier.padding(vertical = 12.dp), color = MaterialTheme.colorScheme.error)
                            NolaActionButton({ load(page, retry = true) }, Modifier.fillMaxWidth().testTag("chat.handoff.retry")) {
                                Text(stringResource(R.string.common_retry))
                            }
                            if (page == null && computers.isEmpty()) TextButton(manage, Modifier.fillMaxWidth()) {
                                Text(stringResource(R.string.chat_manage_host_connection))
                            }
                        } else if (page == null && !loading) item("connect") {
                            Text(stringResource(R.string.handoff_connect_hint), Modifier.padding(vertical = 12.dp))
                            NolaActionButton(connect, Modifier.fillMaxWidth()) { Text(stringResource(R.string.handoff_connect_action)) }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ComputerHandoffConfirmation(
    computer: String,
    conversation: ComputerConversation,
    format: DateFormat,
    submitting: Boolean,
    releasing: Boolean,
    opening: Boolean,
    onCancel: () -> Unit,
    onConfirm: () -> Unit,
) {
    BackHandler(onBack = onCancel)
    Column(
        Modifier.fillMaxSize(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(
            Modifier.weight(1f).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(stringResource(R.string.handoff_confirm), style = MaterialTheme.typography.titleLarge)
            Surface(
                Modifier.fillMaxWidth(), shape = RoundedCornerShape(NolaRadius.panel),
                color = MaterialTheme.colorScheme.surfaceContainer,
            ) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Icon(NolaIcons.Host, null, Modifier.size(18.dp))
                        Text(stringResource(R.string.handoff_source, computer), style = MaterialTheme.typography.bodyMedium)
                    }
                    HorizontalDivider(Modifier.padding(vertical = 4.dp), color = MaterialTheme.colorScheme.outlineVariant)
                    Text(conversation.title.ifBlank { stringResource(R.string.handoff_untitled) },
                        style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.onSurface)
                    ComputerChatMetadata(conversation, format, abbreviatedID = false)
                    Text(stringResource(R.string.handoff_id), style = MaterialTheme.typography.bodyMedium)
                    SelectionContainer {
                        Text(conversation.id, style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurface)
                    }
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(NolaIcons.Lock, null, Modifier.padding(top = 2.dp).size(18.dp))
                Text(stringResource(R.string.handoff_hint), style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurface)
            }
        }
        Column(Modifier.fillMaxWidth().padding(bottom = 8.dp)) {
            NolaActionButton(
                onClick = onConfirm, enabled = !submitting && !releasing && !opening,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("chat.handoff.confirm"),
            ) {
                when {
                    releasing -> Text(stringResource(R.string.handoff_releasing))
                    submitting || opening -> CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                    else -> Text(stringResource(R.string.handoff_take))
                }
            }
            TextButton(
                onCancel, Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("chat.handoff.cancel"), enabled = !submitting,
            ) {
                Text(stringResource(if (opening) R.string.handoff_return else R.string.handoff_choose_other))
            }
        }
    }
}

@Composable
private fun ComputerSourceRow(
    sources: List<ComputerSource>, selectedId: String?, name: String?, manage: () -> Unit, select: (String) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(name?.let { stringResource(R.string.handoff_source, it) }.orEmpty(), Modifier.weight(1f),
            style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
        Box {
            val canSwitch = sources.any { it.hostId != selectedId }
            TextButton({ if (canSwitch) expanded = true else manage() }, Modifier.testTag("chat.handoff.switch")) {
                Text(stringResource(if (canSwitch) R.string.handoff_switch_host else R.string.chat_manage_host_connection))
            }
            NolaMenu(expanded, onDismissRequest = { expanded = false }) {
                sources.forEach { source ->
                    DropdownMenuItem(
                        text = {
                            val duplicate = sources.count { it.name == source.name } > 1
                            Text(if (duplicate) source.name + " · " + source.hostId.takeLast(6) else source.name,
                                maxLines = 2, overflow = TextOverflow.Ellipsis)
                        },
                        leadingIcon = { Icon(if (source.hostId == selectedId) NolaIcons.Check else NolaIcons.Host, null) },
                        onClick = { expanded = false; if (selectedId != source.hostId) select(source.hostId) },
                    )
                }
                HorizontalDivider()
                DropdownMenuItem(text = { Text(stringResource(R.string.chat_manage_host_connection)) },
                    onClick = { expanded = false; manage() }, leadingIcon = { Icon(NolaIcons.Settings, null) })
            }
        }
    }
}

@Composable
private fun ComputerChatRow(
    row: ComputerConversation, format: DateFormat, duplicate: Boolean, select: () -> Unit,
) {
    Column(Modifier.fillMaxWidth().testTag("chat.handoff.row." + row.id)
        .clickable(enabled = !row.locked, role = Role.Button, onClick = select)
        .padding(vertical = 13.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (row.pinned) Icon(NolaIcons.Pin, stringResource(R.string.conversations_section_pinned), Modifier.size(16.dp))
            if (row.archived) Icon(NolaIcons.Archive, stringResource(R.string.expert_archived), Modifier.size(16.dp))
            Text(row.title.ifBlank { stringResource(R.string.handoff_untitled) }, Modifier.weight(1f),
                style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (!row.locked) com.nola.ui.components.NolaPageChevron(contentDescription = stringResource(R.string.handoff_available))
        }
        ComputerChatMetadata(row, format, abbreviatedID = duplicate || row.title.isBlank())
        row.live?.let { LiveChatLine(it) }
        if (row.locked) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Icon(NolaIcons.Lock, null, Modifier.size(16.dp))
                Text(stringResource(R.string.handoff_busy), style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}

@Composable
private fun ComputerChatMetadata(row: ComputerConversation, format: DateFormat, abbreviatedID: Boolean) {
    val details = listOfNotNull(
        if (abbreviatedID) "#" + row.id.takeLast(8) else null,
        row.bot.takeIf { it.isNotBlank() }, row.project.takeIf { it.isNotBlank() },
    )
    if (details.isNotEmpty()) Text(details.joinToString(" · "), style = MaterialTheme.typography.bodyMedium,
        maxLines = 2, overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.onSurfaceVariant)
    if (row.updatedAt > 0) Text(format.format(Date(row.updatedAt)),
        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

package com.nola.ui.screen.chat

import com.nola.ui.components.McpState
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaTextField
import androidx.activity.compose.BackHandler
import com.nola.ui.components.DiscardChangesDialog

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.repository.ConversationNotes
import com.nola.data.repository.SavedConversationNotes
import com.nola.domain.model.ContextUsage
import com.nola.domain.model.DataSourceAccessPolicy
import com.nola.domain.model.McpServerConfig
import com.nola.domain.model.UploadedContent
import com.nola.domain.model.UnifiedDataSource
import com.nola.domain.model.UnifiedDataSourceConnectionState
import com.nola.domain.model.contextSize
import com.nola.domain.model.tokenCount
import com.nola.ui.components.NolaActionButton
import com.nola.ui.components.NolaCard
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaDisclosureChevron
import com.nola.ui.components.NolaSectionTitle
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.NolaSwitch
import com.nola.ui.components.NolaTopAppBar
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.components.NolaGroup
import com.nola.ui.components.NolaGroupDivider
import com.nola.ui.components.NolaSize
import com.nola.ui.screen.settings.SettingsNavRow
import com.nola.ui.components.rememberNolaHaptics
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

enum class ContextDisplayMode { Context, Sources }
private enum class ContextPane { Overview, Knowledge, Tools }

internal const val CHAT_CONTEXT_KNOWLEDGE_TEST_TAG = "chat-context-knowledge"
internal const val CHAT_CONTEXT_WIKI_TEST_TAG = "chat-context-wiki"
internal const val CHAT_CONTEXT_KNOWLEDGE_PANE_TEST_TAG = "chat-context-pane-knowledge"

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatContextScreen(
    displayMode: ContextDisplayMode = ContextDisplayMode.Context,
    conversationId: String,
    conversationTitle: String,
    loadBotContext: (suspend (String) -> BotContextSnapshot?)? = null,
    botStreaming: Boolean = false,
    contextUsage: ContextUsage?,
    knowledgePoints: String,
    conversationWiki: String,
    longTermMemory: String,
    userPreferences: String,
    mcpServers: List<McpServerConfig>,
    skills: List<UploadedContent>,
    documents: List<UploadedContent>,
    onComputer: Boolean, // Then the lists above are the ones of the paired computer.
    dataSources: List<UnifiedDataSource> = emptyList(),
    selectedDataSourceIds: List<String> = emptyList(),
    selectableSourceIds: Set<String> = emptySet(),
    restrictedSourceActions: Map<String, RestrictedSourceAction> = emptyMap(),
    onDataSourceEnabledChange: (String, Boolean) -> Unit = { _, _ -> },
    onDataSourceRestoreDefault: (String) -> Unit = {},
    onSaveNotes: suspend (ConversationNotes, ConversationNotes) -> SavedConversationNotes,
    onLongTermMemoryChange: (String) -> Unit,
    onUserPreferencesChange: (String) -> Unit,
    onDocumentAdd: suspend (UploadedContent) -> Unit,
    onDocumentDelete: (UploadedContent) -> Unit,
    onSaveMemoryProfile: suspend () -> Unit,
    onCompact: suspend () -> Unit,
    onDismissGuardStateChange: (saving: Boolean, dirty: Boolean) -> Unit = { _, _ -> },
    dismissAttemptTick: Int = 0,
    onBack: () -> Unit
) {
    val haptics = rememberNolaHaptics()
    var localKnowledgePoints by rememberSaveable(conversationId) { mutableStateOf(knowledgePoints) }
    var localConversationWiki by rememberSaveable(conversationId) { mutableStateOf(conversationWiki) }
    var syncedKnowledgePoints by remember(conversationId) { mutableStateOf(knowledgePoints) }
    var syncedConversationWiki by remember(conversationId) { mutableStateOf(conversationWiki) }
    var localLongTermMemory by rememberSaveable(longTermMemory) { mutableStateOf(longTermMemory) }
    var localUserPreferences by rememberSaveable(userPreferences) { mutableStateOf(userPreferences) }
    LaunchedEffect(conversationId, knowledgePoints) {
        // An edit keeps the text it began from: Core compares that one when it is saved.
        if (localKnowledgePoints == syncedKnowledgePoints) {
            localKnowledgePoints = knowledgePoints; syncedKnowledgePoints = knowledgePoints
        }
    }
    LaunchedEffect(conversationId, conversationWiki) {
        if (localConversationWiki == syncedConversationWiki) {
            localConversationWiki = conversationWiki; syncedConversationWiki = conversationWiki
        }
    }
    var isSaving by remember { mutableStateOf(false) }
    var isCompacting by remember { mutableStateOf(false) }
    var errorMessage by remember { mutableStateOf<String?>(null) }
    var noticeMessage by remember { mutableStateOf<String?>(null) }
    var selectedContextPane by rememberSaveable(displayMode) { mutableStateOf(ContextPane.Overview) }
    var pendingDocumentDeletion by remember { mutableStateOf<UploadedContent?>(null) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    fun runGuarded(fallbackRes: Int, setBusy: (Boolean) -> Unit = {}, block: suspend () -> Unit) {
        scope.launch {
            setBusy(true); errorMessage = null
            try { block() }
            catch (c: kotlinx.coroutines.CancellationException) { throw c }
            catch (e: Exception) { errorMessage = e.message?.takeIf { it.isNotBlank() } ?: context.getString(fallbackRes) }
            finally { setBusy(false) }
        }
    }
    // Saving was refused because the text also changed elsewhere. Now only the person decides which one stays.
    var notesConflict by remember(conversationId) { mutableStateOf(false) }
    val notesSaves = remember(conversationId) { kotlinx.coroutines.sync.Mutex() }
    fun notesEdited() = localKnowledgePoints != syncedKnowledgePoints || localConversationWiki != syncedConversationWiki
    suspend fun saveNotes() = withContext(kotlinx.coroutines.NonCancellable) {
        notesSaves.withLock {
            val sent = ConversationNotes(localKnowledgePoints, localConversationWiki)
            val base = ConversationNotes(syncedKnowledgePoints, syncedConversationWiki)
            if (sent == base) return@withLock
            val saved = onSaveNotes(sent, base)
            // What was not edited here follows Core. A refused edit stays as it was typed.
            if (localKnowledgePoints == sent.knowledgePoints && (!saved.refused || sent.knowledgePoints == base.knowledgePoints)) localKnowledgePoints = saved.notes.knowledgePoints
            if (localConversationWiki == sent.wiki && (!saved.refused || sent.wiki == base.wiki)) localConversationWiki = saved.notes.wiki
            syncedKnowledgePoints = saved.notes.knowledgePoints; syncedConversationWiki = saved.notes.wiki
            notesConflict = saved.refused
            if (saved.refused) throw IllegalStateException(context.getString(R.string.chat_notes_changed_elsewhere))
        }
    }
    fun useMyNotes() = runGuarded(R.string.chat_save_failed, { isSaving = it }) { saveNotes(); noticeMessage = context.getString(R.string.chat_conversation_knowledge_saved) }
    fun seeOtherNotes() {
        localKnowledgePoints = syncedKnowledgePoints; localConversationWiki = syncedConversationWiki
        notesConflict = false; errorMessage = null
    }
    var discard by rememberSaveable(conversationId) { mutableStateOf(false) }
    val memoryDirty = localLongTermMemory != longTermMemory || localUserPreferences != userPreferences
    val leave: () -> Unit = {
        if (notesEdited()) {
            if (!isSaving) runGuarded(R.string.chat_save_failed, { isSaving = it }) { saveNotes(); onBack() }
        } else onBack()
    }
    val requestBack = { if (!isSaving && !isCompacting) { if (memoryDirty || notesConflict) discard = true else leave() } }
    LaunchedEffect(isSaving, isCompacting, memoryDirty, notesConflict) { onDismissGuardStateChange(isSaving || isCompacting, memoryDirty || notesConflict) }
    DisposableEffect(Unit) { onDispose { onDismissGuardStateChange(false, false) } }
    LaunchedEffect(dismissAttemptTick) { if (dismissAttemptTick > 0) requestBack() }
    BackHandler { requestBack() }
    if (discard) DiscardChangesDialog(onDiscard = { discard = false; if (notesConflict) seeOtherNotes(); leave() }, onKeepEditing = { discard = false })
    pendingDocumentDeletion?.let { doc ->
        ContextDeleteConfirmDialog(
            R.string.chat_document_delete_title,
            stringResource(R.string.chat_document_delete_message, doc.name.ifBlank { stringResource(R.string.chat_imported_document) }),
            { pendingDocumentDeletion = null },
            { onDocumentDelete(doc); pendingDocumentDeletion = null },
        )
    }
    LaunchedEffect(localKnowledgePoints, localConversationWiki, conversationId) {
        if (notesConflict || !notesEdited()) return@LaunchedEffect
        delay(700)
        try {
            saveNotes()
            noticeMessage = context.getString(R.string.chat_conversation_knowledge_saved)
        } catch (c: kotlinx.coroutines.CancellationException) { throw c }
        catch (e: Exception) { errorMessage = e.message?.takeIf { it.isNotBlank() } ?: context.getString(R.string.chat_save_failed) }
    }
    LaunchedEffect(conversationId) { errorMessage = null; noticeMessage = null }
    LaunchedEffect(noticeMessage) { if (noticeMessage != null) { delay(2_600); noticeMessage = null } }
    val activeConversation by rememberUpdatedState(conversationId)
    var documentOwner by rememberSaveable { mutableStateOf<String?>(null) }
    val documentPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        val owner = documentOwner; documentOwner = null
        if (uri == null || owner != activeConversation) return@rememberLauncherForActivityResult
        runGuarded(R.string.chat_document_import_failed) {
            val (name, content) = AndroidAttachmentImportCoordinator(context).contextDocument(uri)
            if (owner != activeConversation) return@runGuarded
            onDocumentAdd(UploadedContent(name = name, content = content, kind = "document"))
            noticeMessage = context.getString(R.string.chat_document_imported)
        }
    }

    Scaffold(
        modifier = Modifier.testTag("chat.context.sheet"),
        containerColor = MaterialTheme.colorScheme.background,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            NolaTopAppBar(
                title = stringResource(when (displayMode) {
                    ContextDisplayMode.Context -> R.string.context
                    ContextDisplayMode.Sources -> R.string.chat_access_sources
                }),
                subtitle = conversationTitle,
                onBack = requestBack,
            ) { }
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).imePadding().verticalScroll(rememberScrollState()).padding(NolaSpacing.lg)) {
            if (displayMode == ContextDisplayMode.Sources) {
                DataSourceCatalogSection(dataSources, selectedDataSourceIds, selectableSourceIds, restrictedSourceActions, onDataSourceEnabledChange, onDataSourceRestoreDefault)
                return@Column
            }
            val statusMessage = errorMessage ?: noticeMessage
            AnimatedVisibility(visible = statusMessage != null, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                val isErr = errorMessage != null
                Row(
                    Modifier.fillMaxWidth().padding(top = NolaSpacing.sm).clip(RoundedCornerShape(NolaRadius.md))
                        .background(if (isErr) MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.72f) else MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.62f))
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(9.dp),
                ) {
                    Icon(if (isErr) NolaIcons.Error else NolaIcons.Check, null, tint = if (isErr) MaterialTheme.colorScheme.error else NolaColors.success, modifier = Modifier.size(17.dp))
                    Column(Modifier.weight(1f)) {
                        Text(statusMessage.orEmpty(), style = MaterialTheme.typography.bodySmall,
                            color = if (isErr) MaterialTheme.colorScheme.onErrorContainer else MaterialTheme.colorScheme.onSecondaryContainer)
                        if (notesConflict && isErr) Row(horizontalArrangement = Arrangement.spacedBy(18.dp)) {
                            TextButton(onClick = ::useMyNotes, enabled = !isSaving, contentPadding = PaddingValues(0.dp), modifier = Modifier.testTag("chat.context.notes.mine")) {
                                Text(stringResource(R.string.chat_notes_use_mine), style = MaterialTheme.typography.labelMedium)
                            }
                            TextButton(onClick = ::seeOtherNotes, enabled = !isSaving, contentPadding = PaddingValues(0.dp), modifier = Modifier.testTag("chat.context.notes.other")) {
                                Text(stringResource(R.string.chat_notes_see_other), style = MaterialTheme.typography.labelMedium)
                            }
                        }
                    }
                }
            }

            if (displayMode == ContextDisplayMode.Context) {
                Spacer(Modifier.height(NolaSpacing.md))
                com.nola.ui.components.NolaSlidingTabs(
                    items = ContextPane.entries, selected = selectedContextPane,
                    title = { pane -> stringResource(when (pane) {
                        ContextPane.Overview -> R.string.chat_context_tab_overview
                        ContextPane.Knowledge -> R.string.chat_context_tab_knowledge
                        ContextPane.Tools -> R.string.chat_context_tab_tools
                    }) },
                    tag = { pane -> if (pane == ContextPane.Knowledge) CHAT_CONTEXT_KNOWLEDGE_PANE_TEST_TAG else "chat.context.pane.${pane.name}" },
                ) { haptics.selection(); selectedContextPane = it }

                if (selectedContextPane == ContextPane.Overview) {
                    if (loadBotContext != null) {
                        BotContextDisclosure(conversationId, botStreaming, loadBotContext)
                    }
                    if (contextUsage != null) {
                        NolaGroup(stringResource(R.string.chat_context_usage_section), Modifier.padding(top = NolaSpacing.md)) { Column(Modifier.padding(NolaSpacing.lg)) {
                            ContextStructureDonutSection(contextUsage)
                            Spacer(Modifier.height(NolaSpacing.md))
                            PromptCacheHitRateBanner(contextUsage)
                            Spacer(Modifier.height(NolaSpacing.md))
                            val muted = MaterialTheme.colorScheme.onSurfaceVariant
                            var showsDetails by rememberSaveable { mutableStateOf(false) }
                            Row(
                                Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.sm)).clickable(role = Role.Button) { showsDetails = !showsDetails }
                                    .testTag("chat.context.details").heightIn(min = 48.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(stringResource(R.string.scheduled_result_technical_details), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                                com.nola.ui.components.NolaDisclosureChevron(expanded = showsDetails)
                            }
                            if (showsDetails) {
                                Text(stringResource(if (contextUsage.contextIsEstimated) R.string.chat_context_estimated_request else R.string.chat_context_measured_request),
                                    style = MaterialTheme.typography.bodySmall, color = muted)
                                contextUsage.cacheDiagnosticRequestId?.let {
                                    Text(stringResource(R.string.chat_cache_request_identity, it), style = MaterialTheme.typography.bodySmall, color = muted)
                                }
                                contextUsage.cacheReportedRequests?.let {
                                    Text(stringResource(R.string.chat_cache_coverage, it, contextUsage.cacheUnreportedRequests ?: 0L), style = MaterialTheme.typography.bodySmall, color = muted)
                                }
                                val cacheStatus = contextUsage.promptCacheStatus?.let { status ->
                                    stringResource(when (status) {
                                        "disabled" -> R.string.chat_cache_disabled
                                        "invalid_identity" -> R.string.chat_cache_invalid
                                        "first_request" -> R.string.chat_cache_first_request
                                        "hit" -> R.string.chat_cache_hit
                                        "write" -> R.string.chat_cache_stored
                                        "miss" -> R.string.chat_cache_miss
                                        "stable_candidate" -> R.string.chat_cache_candidate
                                        else -> R.string.chat_cache_unknown
                                    })
                                }
                                val metrics = buildList {
                                    cacheStatus?.let { add(stringResource(R.string.chat_metric_prompt_cache) to it) }
                                    contextUsage.cachedInputTokens?.let { add(stringResource(R.string.chat_metric_cache_read) to it.toString()) }
                                    contextUsage.cacheWriteInputTokens?.let { add(stringResource(R.string.chat_metric_cache_write) to it.toString()) }
                                }.filter { (_, value) -> value != "0" }
                                metrics.chunked(2).forEach { row ->
                                    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                                        row.forEach { (label, value) ->
                                            Column(Modifier.weight(1f)) {
                                                Text(label, style = MaterialTheme.typography.labelSmall, color = muted)
                                                Text(value, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                                            }
                                        }
                                        repeat(2 - row.size) { Spacer(Modifier.weight(1f)) }
                                    }
                                }
                            }
                            Spacer(Modifier.height(NolaSpacing.sm))
                            OutlinedButton(
                                onClick = { runGuarded(R.string.common_unknown_error, { isCompacting = it }) { onCompact() } },
                                shape = com.nola.ui.components.NolaDialogTokens.optionShape,
                                colors = com.nola.ui.components.nolaOptionButtonColors(),
                                border = com.nola.ui.components.nolaOptionButtonBorder(),
                                modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp).testTag("chat.context.compact"),
                                enabled = !isSaving && !isCompacting,
                            ) {
                                if (isCompacting) { CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp); Spacer(Modifier.width(8.dp)) }
                                Text(stringResource(R.string.chat_run_compact))
                            }
                        } }
                    }
                    Spacer(Modifier.height(NolaSpacing.md))
                    DataSourceCatalogSection(dataSources, selectedDataSourceIds, selectableSourceIds, restrictedSourceActions, onDataSourceEnabledChange, onDataSourceRestoreDefault)
                }

                if (selectedContextPane == ContextPane.Knowledge) {
                    ContextTextEditorSection(R.string.chat_conversation_knowledge, R.string.chat_conversation_knowledge_placeholder, localKnowledgePoints, { localKnowledgePoints = it }, 4..9, CHAT_CONTEXT_KNOWLEDGE_TEST_TAG)
                    ContextTextEditorSection(R.string.chat_conversation_wiki, R.string.chat_conversation_wiki_placeholder, localConversationWiki, { localConversationWiki = it }, 5..12, CHAT_CONTEXT_WIKI_TEST_TAG)
                    ContextTextEditorSection(R.string.chat_long_term_memory_global, R.string.chat_long_term_memory_placeholder, localLongTermMemory, { localLongTermMemory = it }, 3..8)
                    ContextTextEditorSection(R.string.chat_user_preferences_global, R.string.chat_user_preferences_placeholder, localUserPreferences, { localUserPreferences = it }, 3..8)
                    Spacer(Modifier.height(NolaSpacing.lg))
                    NolaActionButton(
                        onClick = {
                            runGuarded(R.string.chat_save_failed, { isSaving = it }) {
                                onLongTermMemoryChange(localLongTermMemory)
                                onUserPreferencesChange(localUserPreferences)
                                saveNotes()
                                onSaveMemoryProfile(); noticeMessage = context.getString(R.string.chat_memory_saved)
                            }
                        },
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                        enabled = memoryDirty && !isSaving && !isCompacting,
                    ) {
                        if (isSaving) { CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = LocalContentColor.current); Spacer(Modifier.width(8.dp)) }
                        Text(stringResource(R.string.chat_save_memory_preferences))
                    }
                }

                if (selectedContextPane == ContextPane.Tools) {
                    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.lg), modifier = Modifier.padding(top = NolaSpacing.md)) {
                        NolaGroup(stringResource(R.string.chat_skills_title)) {
                            if (skills.isEmpty()) NothingHere(stringResource(R.string.chat_no_skills))
                            skills.forEachIndexed { index, skill ->
                                if (index > 0) NolaGroupDivider()
                                ThingRow(skill.name, skill.description)
                            }
                        }
                        NolaGroup(stringResource(if (onComputer) R.string.chat_mcp_capabilities else R.string.chat_local_mcp_servers)) {
                            if (mcpServers.isEmpty()) NothingHere(stringResource(if (onComputer) R.string.chat_host_mcp_empty else R.string.chat_local_mcp_empty))
                            mcpServers.forEachIndexed { index, server ->
                                if (index > 0) NolaGroupDivider()
                                McpServerRow(server)
                            }
                        }
                        NolaGroup(stringResource(R.string.chat_user_documents)) {
                            if (documents.isEmpty()) NothingHere(stringResource(R.string.chat_no_documents))
                            documents.forEachIndexed { index, document ->
                                if (index > 0) NolaGroupDivider()
                                ThingRow(document.name, stringResource(R.string.chat_characters_format, document.content.length)) {
                                    if (!onComputer) IconButton(onClick = { pendingDocumentDeletion = document }) {
                                        Icon(NolaIcons.Trash, stringResource(R.string.common_delete), Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                }
                            }
                            if (!onComputer) {
                                NolaGroupDivider()
                                SettingsNavRow(stringResource(R.string.chat_import_text_document), icon = NolaIcons.Plus) {
                                    documentOwner = conversationId
                                    documentPicker.launch(arrayOf(
                                        "text/*", "application/json", "application/pdf", "application/msword", "application/vnd.ms-powerpoint",
                                        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                                        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                                        "application/vnd.ms-excel", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                                    ))
                                }
                            }
                        }
                    }
                }
            }
            Spacer(Modifier.height(NolaSpacing.xxl))
        }
    }
}

@Composable
private fun NothingHere(text: String) = Text(
    text, Modifier.padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
    MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium,
)

@Composable
private fun ThingRow(name: String, about: String, end: @Composable () -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(name, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (about.isNotBlank()) Text(about, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        end()
    }
}

/** What a server offers, shown when it is opened. */
@Composable
private fun McpServerRow(server: McpServerConfig) {
    var open by rememberSaveable(server.serverId.ifBlank { server.name }) { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().clickable(role = Role.Button) { open = !open }
            .heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
        verticalArrangement = Arrangement.Center,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(server.name.ifBlank { server.url }, style = MaterialTheme.typography.bodyMedium)
                if (server.enabled) McpState(server)
                else Text(stringResource(R.string.common_disabled), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            com.nola.ui.components.NolaDisclosureChevron(expanded = open)
        }
        AnimatedVisibility(open, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
            Column(Modifier.padding(top = NolaSpacing.sm), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
                val note = if (server.availability == "authorization_required") stringResource(R.string.mcp_sign_in_on_computer) else server.error
                val offers = listOf(
                    R.string.chat_host_mcp_tools to server.tools, R.string.chat_host_mcp_resources to server.resources,
                    R.string.chat_host_mcp_templates to server.resourceTemplates, R.string.chat_host_mcp_prompts to server.prompts,
                ).filter { it.second.isNotEmpty() }.map { (label, names) -> "${stringResource(label)} · ${names.joinToString(", ")}" }
                (listOf(server.url, note, server.protocolVersion?.takeIf(String::isNotBlank)?.let { stringResource(R.string.chat_host_mcp_protocol, it) }) + offers)
                    .filterNot { it.isNullOrBlank() }.forEach {
                        Text(it.orEmpty(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
            }
        }
    }
}

@Composable
private fun ContextDeleteConfirmDialog(
    titleRes: Int,
    message: String,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    com.nola.ui.components.NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(titleRes)) },
        text = { Text(message) },
        confirmButton = {
            NolaActionButton(onClick = onConfirm, destructive = true, modifier = Modifier.heightIn(min = 44.dp)) {
                Text(stringResource(R.string.common_delete))
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

/** A text that the person keeps here. The panel itself is the field. */
@Composable
private fun ContextTextEditorSection(
    titleRes: Int, placeholderRes: Int, value: String, onValueChange: (String) -> Unit, lines: IntRange, tag: String? = null,
) {
    NolaGroup(stringResource(titleRes), Modifier.padding(top = NolaSpacing.md)) {
        BasicTextField(
            value, onValueChange, (if (tag != null) Modifier.testTag(tag) else Modifier).fillMaxWidth(),
            textStyle = MaterialTheme.typography.bodyMedium.copy(color = MaterialTheme.colorScheme.onSurface),
            cursorBrush = SolidColor(MaterialTheme.colorScheme.primary), minLines = lines.first, maxLines = lines.last,
            decorationBox = { field ->
                Box(Modifier.padding(horizontal = NolaSpacing.lg, vertical = 14.dp)) {
                    if (value.isEmpty()) Text(stringResource(placeholderRes), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f))
                    field()
                }
            },
        )
    }
}

@Composable
private fun DataSourceCatalogSection(
    dataSources: List<UnifiedDataSource>,
    selectedDataSourceIds: List<String>,
    selectableSourceIds: Set<String>,
    restrictedSourceActions: Map<String, RestrictedSourceAction>,
    onEnabledChange: (String, Boolean) -> Unit,
    onRestoreDefault: (String) -> Unit
) {
    NolaGroup(stringResource(R.string.chat_metric_data_sources)) {
        if (dataSources.isEmpty()) ThingRow(stringResource(R.string.data_sources_empty_title), stringResource(R.string.data_sources_empty_detail))
        dataSources.forEachIndexed { index, source ->
            if (index > 0) NolaGroupDivider()
            Column(Modifier.padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm)) {
                DataSourceCatalogRow(source, selectedDataSourceIds, selectableSourceIds, onEnabledChange, onRestoreDefault)
                restrictedSourceActions[source.id]?.let { action ->
                    RestrictedSourceButton(source.id, action) { value ->
                        if (value == null) onRestoreDefault(source.id) else onEnabledChange(source.id, value)
                    }
                }
            }
        }
    }
}

@Composable
internal fun DataSourceCatalogRow(
    source: UnifiedDataSource,
    selectedDataSourceIds: List<String>,
    selectableSourceIds: Set<String>,
    onEnabledChange: (String, Boolean) -> Unit,
    onRestoreDefault: (String) -> Unit,
) {
    val statusTint = when (source.connectionState) {
        UnifiedDataSourceConnectionState.Ready -> NolaColors.success
        UnifiedDataSourceConnectionState.Disabled -> MaterialTheme.colorScheme.onSurfaceVariant
        UnifiedDataSourceConnectionState.NeedsPermission -> NolaColors.warning
        UnifiedDataSourceConnectionState.Unavailable, UnifiedDataSourceConnectionState.Error -> NolaColors.danger
    }
    val customId = source.metadata["customSourceId"]
    val accessPolicy = source.metadata["accessPolicy"]?.let { runCatching { DataSourceAccessPolicy.valueOf(it) }.getOrNull() }
    val selectionId = source.id
    val toggleChecked = if (accessPolicy != null) selectionId in selectedDataSourceIds else source.connectionState == UnifiedDataSourceConnectionState.Ready
    val canToggle = selectionId in selectableSourceIds
    val selectionModifier = if (accessPolicy != null) Modifier.testTag("chat.data-source.$selectionId").clip(RoundedCornerShape(NolaRadius.sm))
        .toggleable(value = toggleChecked, enabled = canToggle, role = Role.Switch) { onEnabledChange(selectionId, it) }.heightIn(min = 48.dp) else Modifier
    val detailText = listOfNotNull(
        dataSourceKindLabel(source),
        source.metadata["characters"]?.let { stringResource(R.string.data_sources_characters_count, it) },
    ).joinToString(" · ")
    val muted = MaterialTheme.colorScheme.onSurfaceVariant

    Row(Modifier.fillMaxWidth().then(selectionModifier), verticalAlignment = Alignment.Top) {
        Icon(NolaIcons.Data, null, Modifier.padding(top = 4.dp).size(18.dp), tint = statusTint)
        Spacer(Modifier.width(NolaSpacing.sm))
        Column(Modifier.weight(1f)) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Text(source.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                Spacer(Modifier.width(NolaSpacing.sm))
                if (accessPolicy != null) NolaSwitch(checked = toggleChecked, onCheckedChange = null, enabled = canToggle)
                else Text(dataSourceStatusLabel(source.connectionState), style = MaterialTheme.typography.labelSmall, color = statusTint, fontWeight = FontWeight.SemiBold)
            }
            if (detailText.isNotBlank()) Text(detailText, style = MaterialTheme.typography.labelSmall, color = muted, maxLines = 1)
            source.metadata["reader"]?.takeIf(String::isNotBlank)?.let { Text(it, style = MaterialTheme.typography.labelSmall, color = muted) }
            source.location?.takeIf(String::isNotBlank)?.let { Text(it, style = MaterialTheme.typography.labelSmall, color = muted, maxLines = 2, overflow = TextOverflow.Ellipsis) }
            accessPolicy?.let { Text(dataSourcePolicyLabel(it), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary) }
            if (customId != null && canToggle) {
                TextButton(
                    onClick = { onRestoreDefault(selectionId) },
                    colors = ButtonDefaults.textButtonColors(contentColor = muted),
                    contentPadding = androidx.compose.foundation.layout.PaddingValues(vertical = 8.dp),
                    modifier = Modifier.testTag("chat.data-source.restore.$selectionId"),
                ) { Text(stringResource(R.string.chat_data_source_restore_default), style = MaterialTheme.typography.bodySmall) }
            }
        }
    }
}

@Composable
private fun dataSourceStatusLabel(state: UnifiedDataSourceConnectionState): String = when (state) {
    UnifiedDataSourceConnectionState.Ready -> stringResource(R.string.data_sources_status_ready)
    UnifiedDataSourceConnectionState.Disabled -> stringResource(R.string.data_sources_status_disabled)
    UnifiedDataSourceConnectionState.NeedsPermission -> stringResource(R.string.data_sources_status_access_needed)
    UnifiedDataSourceConnectionState.Unavailable -> stringResource(R.string.data_sources_status_unavailable)
    UnifiedDataSourceConnectionState.Error -> stringResource(R.string.data_sources_status_error)
}

@Composable
private fun dataSourceKindLabel(source: UnifiedDataSource): String = when (source.kind) {
    com.nola.domain.model.UnifiedDataSourceKind.Health -> stringResource(R.string.data_sources_kind_health)
    com.nola.domain.model.UnifiedDataSourceKind.UploadedDocument -> stringResource(R.string.data_sources_kind_document)
    com.nola.domain.model.UnifiedDataSourceKind.Mcp -> stringResource(R.string.data_sources_kind_mcp)
    com.nola.domain.model.UnifiedDataSourceKind.Rss -> stringResource(R.string.data_sources_kind_rss)
    com.nola.domain.model.UnifiedDataSourceKind.Sqlite -> stringResource(R.string.data_sources_kind_sqlite)
    com.nola.domain.model.UnifiedDataSourceKind.Git -> stringResource(R.string.data_sources_kind_git)
    com.nola.domain.model.UnifiedDataSourceKind.Imap -> stringResource(R.string.data_sources_kind_imap)
    com.nola.domain.model.UnifiedDataSourceKind.File,
    com.nola.domain.model.UnifiedDataSourceKind.Folder -> stringResource(R.string.data_sources_kind_file)
    com.nola.domain.model.UnifiedDataSourceKind.WebHost -> stringResource(R.string.data_sources_kind_host)
    else -> stringResource(R.string.data_sources_kind_external)
}

@Composable
private fun dataSourcePolicyLabel(policy: DataSourceAccessPolicy): String = when (policy) {
    DataSourceAccessPolicy.DefaultEnabled -> stringResource(R.string.data_sources_policy_default)
    DataSourceAccessPolicy.ConversationOptIn -> stringResource(R.string.data_sources_policy_conversation)
    DataSourceAccessPolicy.AskWhenRelevant -> stringResource(R.string.data_sources_policy_ask)
    DataSourceAccessPolicy.Blocked -> stringResource(R.string.data_sources_policy_blocked)
}

internal data class ContextDonutBreakdown(
    val systemTokens: Int,
    val toolsTokens: Int,
    val memoryTokens: Int,
    val historyTokens: Int,
    val remainingTokens: Int,
    val denominatorTokens: Int,
)

internal fun computeContextDonutBreakdown(usage: ContextUsage): ContextDonutBreakdown {
    val b = usage.breakdown
    // A computer with an earlier version only says how much is used. Then all of it counts as the conversation.
    val parts = b.system + b.tools + b.memory + b.history
    val historyTokens = if (parts == 0) usage.totalTokens else b.history
    val usedTotal = maxOf(usage.totalTokens, parts)
    val denominator = maxOf(usage.maxTokens, usedTotal, 1)
    val remaining = (usage.maxTokens - usedTotal).coerceAtLeast(0)
    return ContextDonutBreakdown(
        systemTokens = b.system,
        toolsTokens = b.tools,
        memoryTokens = b.memory,
        historyTokens = historyTokens,
        remainingTokens = remaining,
        denominatorTokens = denominator,
    )
}

internal fun resolvePromptCacheHitRatePercent(usage: ContextUsage): Double? {
    val cached = usage.cachedInputTokens
    val input = usage.totalTokens
    usage.cacheHitRateBps?.let { bps ->
        val reported = usage.cacheReportedRequests
        val hasReported = reported == null || reported > 0L
        val isUnreportedZero = bps <= 0 && (!hasReported || ((cached == null || cached <= 0) && input <= 0))
        if (!isUnreportedZero) {
            return (bps / 100.0).coerceIn(0.0, 100.0)
        }
    }
    val cacheRead = cached ?: return null
    if (cacheRead <= 0 && input <= 0) return null
    if (input <= 0) return null
    return ((cacheRead.coerceAtLeast(0).toDouble() / input.toDouble()) * 100.0).coerceIn(0.0, 100.0)
}

private val ContextSegmentSystemColor = Color(0xFF6366F1)
private val ContextSegmentToolsColor = Color(0xFFF97316)
private val ContextSegmentMemoryColor = Color(0xFF14B8A6)
private val ContextSegmentHistoryColor = Color(0xFF06B6D4)

@Composable
private fun ContextStructureDonutSection(contextUsage: ContextUsage) {
    val breakdown = remember(contextUsage) { computeContextDonutBreakdown(contextUsage) }
    val trackColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f)
    val usagePercentInt = contextUsage.usagePercent.toInt().coerceIn(0, 100)
    val segments = listOf(
        Triple(stringResource(R.string.context_segment_system), breakdown.systemTokens, ContextSegmentSystemColor),
        Triple(stringResource(R.string.context_segment_tools), breakdown.toolsTokens, ContextSegmentToolsColor),
        Triple(stringResource(R.string.context_segment_memory), breakdown.memoryTokens, ContextSegmentMemoryColor),
        Triple(stringResource(R.string.context_segment_history), breakdown.historyTokens, ContextSegmentHistoryColor),
    )

    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
        Box(Modifier.size(144.dp), contentAlignment = Alignment.Center) {
            Canvas(Modifier.fillMaxSize().padding(8.dp)) {
                val strokeWidth = 14.dp.toPx()
                val arcSize = Size(size.width - strokeWidth, size.height - strokeWidth)
                val topLeft = Offset(strokeWidth / 2f, strokeWidth / 2f)
                // Flat ends: round ones lie over each other when a chat is still short.
                val stroke = Stroke(width = strokeWidth, cap = StrokeCap.Butt)
                drawArc(trackColor, 0f, 360f, false, topLeft, arcSize, style = stroke)
                val denom = breakdown.denominatorTokens.toFloat().coerceAtLeast(1f)
                val active = segments.filter { it.second > 0 }
                var startAngle = -90f
                active.forEach { (_, count, color) ->
                    val rawSweep = (count.toFloat() / denom) * 360f
                    drawArc(color, startAngle, rawSweep - if (rawSweep > 6f) 1.5f else 0f, false, topLeft, arcSize, style = stroke)
                    startAngle += rawSweep
                }
            }
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Text("$usagePercentInt%", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold,
                    color = if (usagePercentInt >= 80) NolaColors.warning else MaterialTheme.colorScheme.onSurface)
                Text("${tokenCount(contextUsage.totalTokens.toLong(), contextUsage.maxTokens.toLong())} / ${contextSize(contextUsage.maxTokens.toLong())}",
                    style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
            }
        }
        val legendItems = segments + Triple(stringResource(R.string.context_segment_remaining), breakdown.remainingTokens, trackColor)
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            legendItems.chunked(2).forEach { pair ->
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
                    pair.forEach { (label, count, color) ->
                        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            Box(Modifier.size(8.dp).clip(CircleShape).background(color))
                            Text(label, Modifier.weight(1f), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(tokenCount(count.toLong(), contextUsage.maxTokens.toLong()), style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                        }
                    }
                    repeat(2 - pair.size) { Spacer(Modifier.weight(1f)) }
                }
            }
        }
    }
}

@Composable
private fun PromptCacheHitRateBanner(contextUsage: ContextUsage) {
    val hitRatePercent = remember(contextUsage) { resolvePromptCacheHitRatePercent(contextUsage) }
    val accentColor = when {
        hitRatePercent == null -> MaterialTheme.colorScheme.onSurfaceVariant
        hitRatePercent >= 60.0 -> NolaColors.success
        hitRatePercent >= 25.0 -> NolaColors.warning
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    val rateLabel = hitRatePercent?.let { String.format(java.util.Locale.getDefault(), "%.1f%%", it) } ?: "—"
    val detailLabel = when {
        contextUsage.cachedInputTokens != null && contextUsage.totalTokens > 0 ->
            stringResource(R.string.chat_cache_hit_ratio_format, tokenCount(contextUsage.cachedInputTokens.toLong(), contextUsage.maxTokens.toLong()), tokenCount(contextUsage.totalTokens.toLong(), contextUsage.maxTokens.toLong()))
        hitRatePercent != null -> stringResource(R.string.chat_cache_conversation_rate)
        else -> stringResource(R.string.chat_cache_no_data)
    }
    HorizontalDivider(thickness = 0.5.dp, color = NolaColors.hairlineBorder)
    Row(
        Modifier.fillMaxWidth().padding(top = NolaSpacing.md),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(stringResource(R.string.chat_cache_hit_rate_title), style = MaterialTheme.typography.bodyMedium)
            Text(detailLabel, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Text(rateLabel, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = accentColor)
    }
}

@kotlinx.serialization.Serializable
data class BotContextSnapshot(
    val text: String,
    val estimated_tokens: Int,
    val memory_tokens: Int,
    val memory_budget: Int,
    val truncated: List<String>,
    val unreadable: List<String>,
)

@Composable
private fun BotContextDisclosure(id: String, streaming: Boolean, load: suspend (String) -> BotContextSnapshot?) {
    var expanded by remember(id) { mutableStateOf(false) }
    TextButton(onClick = { expanded = !expanded }) {
        Text(stringResource(R.string.bot_context_title))
    }
    if (!expanded) return
    var result by remember(id, streaming) { mutableStateOf<BotContextSnapshot?>(null) }
    var failed by remember(id, streaming) { mutableStateOf(false) }
    var pending by remember(id, streaming) { mutableStateOf(true) }
    LaunchedEffect(id, streaming) {
        try { result = load(id) }
        catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
        catch (_: Exception) { failed = true }
        finally { pending = false }
    }
    val snapshot = result
    NolaCard {
        when {
            pending -> androidx.compose.material3.LinearProgressIndicator(Modifier.fillMaxWidth())
            failed -> Text(stringResource(R.string.bot_context_failed))
            snapshot == null -> Text(stringResource(R.string.bot_context_empty))
            else -> {
                Text(stringResource(R.string.bot_context_tokens) + " · " + snapshot.estimated_tokens)
                Text("memory.md · ${snapshot.memory_tokens} / ${snapshot.memory_budget}")
                if (snapshot.truncated.isNotEmpty()) {
                    Text(stringResource(R.string.bot_context_trimmed) + " · " + snapshot.truncated.joinToString())
                }
                if (snapshot.unreadable.isNotEmpty()) {
                    Text(stringResource(R.string.bot_context_failed) + " · " + snapshot.unreadable.joinToString(),
                        color = MaterialTheme.colorScheme.error)
                }
                androidx.compose.foundation.text.selection.SelectionContainer {
                    Text(snapshot.text, style = MaterialTheme.typography.bodySmall)
                }
            }
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.screen.chat

import com.nola.ui.screen.intelligence.localizedTitle
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Search
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import com.nola.ui.components.BuiltinToolNames
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.text.font.FontWeight
import com.nola.data.repository.ExpertRoleCatalog
import com.nola.data.repository.ExpertRoleTemplate
import com.nola.data.repository.expertRoleText
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.ui.components.NolaBadge
import com.nola.ui.components.NolaDisclosureBar
import com.nola.ui.components.NolaDropdownBar
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaTopAppBar
import com.nola.data.repository.AgentDirectory
import com.nola.data.repository.PersistentAgent
import com.nola.domain.model.ModelInfo
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*

internal interface ExpertManagementDataSource {
    suspend fun expertEditorScope(): ChatViewModel.ExpertEditorScope
    suspend fun directory(conversationId: String?, storeEpoch: String?): AgentDirectory
    suspend fun roleTemplates(conversationId: String?, storeEpoch: String?): ExpertRoleCatalog
    suspend fun readableExpertTemplates(): com.nola.data.local.ReadableExpertTemplateCatalog
    suspend fun expertDefaultReasoningEfforts(): List<String>
    suspend fun reasoningEfforts(model: ModelInfo): List<String>
    suspend fun createAgent(
        conversationId: String?,
        storeEpoch: String?,
        name: String,
        defaults: JsonObject,
        snapshot: AgentDirectory,
        description: String,
        agentId: String,
    ): AgentDirectory
    suspend fun updateAgent(
        conversationId: String?,
        storeEpoch: String?,
        original: PersistentAgent,
        name: String,
        description: String,
        snapshot: AgentDirectory,
    ): AgentDirectory
    fun refreshConversationExperts(restoreSelection: Boolean)
}

/** Directory management only: no room creation or independent chat admission. */
@Composable
internal fun ExpertManagementPanel(viewModel: ChatViewModel, localDirectory: Boolean = false, onBack: () -> Unit) {
    val state = if (localDirectory) {
        val modelCatalog = remember(viewModel) { viewModel.uiState.map { it.availableModels }.distinctUntilChanged() }
        val models by modelCatalog.collectAsStateWithLifecycle(initialValue = emptyList())
        remember(models) { ChatUiState(availableModels = models) }
    } else viewModel.uiState.collectAsStateWithLifecycle().value
    val dataSource = remember(viewModel, localDirectory) {
        object : ExpertManagementDataSource {
            private suspend fun repository(conversationId: String?, storeEpoch: String?) =
                if (localDirectory) viewModel.agentRooms else viewModel.expertRoomRepository(conversationId, storeEpoch)

            override suspend fun expertEditorScope(): ChatViewModel.ExpertEditorScope =
                if (localDirectory) ChatViewModel.ExpertEditorScope(false, emptyList(), null, emptyMap())
                else viewModel.expertEditorScope()

            override suspend fun directory(conversationId: String?, storeEpoch: String?): AgentDirectory =
                withContext(Dispatchers.IO) {
                    repository(conversationId, storeEpoch).directory()
                }

            override suspend fun roleTemplates(conversationId: String?, storeEpoch: String?): ExpertRoleCatalog =
                withContext(Dispatchers.IO) {
                    repository(conversationId, storeEpoch).roleTemplates()
                }

            override suspend fun readableExpertTemplates(): com.nola.data.local.ReadableExpertTemplateCatalog =
                viewModel.readableExpertTemplates(localDirectory)

            override suspend fun expertDefaultReasoningEfforts(): List<String> =
                viewModel.expertDefaultReasoningEfforts()

            override suspend fun reasoningEfforts(model: ModelInfo): List<String> =
                withContext(Dispatchers.IO) { viewModel.reasoningEfforts(model) }

            override suspend fun createAgent(
                conversationId: String?,
                storeEpoch: String?,
                name: String,
                defaults: JsonObject,
                snapshot: AgentDirectory,
                description: String,
                agentId: String,
            ): AgentDirectory = withContext(Dispatchers.IO) {
                repository(conversationId, storeEpoch)
                    .createAgent(name, defaults, snapshot, description, agentId)
            }

            override suspend fun updateAgent(
                conversationId: String?,
                storeEpoch: String?,
                original: PersistentAgent,
                name: String,
                description: String,
                snapshot: AgentDirectory,
            ): AgentDirectory = withContext(Dispatchers.IO) {
                repository(conversationId, storeEpoch)
                    .updateAgent(original, name, description, snapshot)
            }

            override fun refreshConversationExperts(restoreSelection: Boolean) {
                if (!localDirectory) viewModel.refreshConversationExperts(restoreSelection = restoreSelection)
            }
        }
    }
    ExpertManagementPanel(state = state, dataSource = dataSource, loadSets = viewModel::availableToolsets, isFullScreen = localDirectory, onBack = onBack)
}

@Composable
internal fun ExpertManagementPanel(
    state: ChatUiState,
    dataSource: ExpertManagementDataSource,
    loadSets: suspend () -> List<com.nola.data.local.ToolsetDef> = { emptyList() },
    isFullScreen: Boolean = false,
    onBack: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    fun finishTextEntry() { focusManager.clearFocus(); keyboard?.hide() }
    var editorScope by remember(state.conversationId, state.executionHostBinding) { mutableStateOf<ChatViewModel.ExpertEditorScope?>(null) }
    val sourceKey = "${state.conversationId}:${state.executionHostBinding}:${editorScope?.sourceIdentity}"
    var directory by remember(state.conversationId, state.executionHostBinding) { mutableStateOf<AgentDirectory?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var editorOwnerKey by rememberSaveable { mutableStateOf<String?>(null) }
    var editing by rememberSaveable { mutableStateOf(false) }
    var editingID by rememberSaveable { mutableStateOf<String?>(null) }
    var newAgentID by rememberSaveable { mutableStateOf<String?>(null) }
    var name by rememberSaveable { mutableStateOf("") }
    var description by rememberSaveable { mutableStateOf("") }
    var executorJSON by rememberSaveable { mutableStateOf<String?>(null) }
    val executor = remember(executorJSON) { executorJSON?.let { Json.parseToJsonElement(it).jsonObject } }
    var supportsExecutors by remember(state.conversationId, state.executionHostBinding) { mutableStateOf(false) }
    val executors = editorScope?.executors.orEmpty().filter { supportsExecutors && it.id != "nola" }
    val executorKind = executor?.get("backend")?.jsonPrimitive?.contentOrNull
    val backend = executors.firstOrNull { expertExecutorBinding(it.id)["backend"]?.jsonPrimitive?.content == executorKind }
    var executorMenu by remember { mutableStateOf(false) }
    var executorModelMenu by remember { mutableStateOf(false) }
    var inheritModel by rememberSaveable { mutableStateOf(true) }
    var modelID by rememberSaveable { mutableStateOf<String?>(null) }
    var modelMenu by remember { mutableStateOf(false) }
    var modelSelectionTouched by rememberSaveable { mutableStateOf(false) }
    var resetModelParameters by rememberSaveable { mutableStateOf<String?>(null) }
    var originalModelSelection by rememberSaveable { mutableStateOf<String?>(null) }
    var templateCatalog by remember { mutableStateOf<com.nola.data.local.ReadableExpertTemplateCatalog?>(null) }
    var templateCatalogFailed by remember { mutableStateOf(false) }
    var roles by remember { mutableStateOf<List<ExpertRoleTemplate>>(emptyList()) }
    var catalogReady by remember { mutableStateOf(false) }
    val catalogUnavailableMessage = stringResource(R.string.expert_role_catalog_unavailable)
    val saveFailedMessage = stringResource(R.string.chat_save_failed)
    val sourceChangedMessage = stringResource(R.string.expert_editor_source_changed)
    val selectedModelUnavailableMessage = stringResource(R.string.expert_editor_selected_model_unavailable)
    val selectedTemplateUnreadableMessage = stringResource(R.string.expert_editor_selected_template_unreadable)
    val language = LocalConfiguration.current.locales[0].toLanguageTag()
    var effort by rememberSaveable { mutableStateOf("automatic") }
    var effortMenu by remember { mutableStateOf(false) }
    var declaredEfforts by remember { mutableStateOf<List<String>>(emptyList()) }
    var templateID by rememberSaveable { mutableStateOf<String?>(null) }
    var originalTemplateSelection by rememberSaveable { mutableStateOf<String?>(null) }
    var templateSelectionTouched by rememberSaveable { mutableStateOf(false) }
    var templateMenu by remember { mutableStateOf(false) }
    var colorID by rememberSaveable { mutableStateOf<String?>(null) }
    var draftColorKey by rememberSaveable { mutableStateOf(ExpertBubbleColor.Blue.key) }
    var systemPrompt by rememberSaveable { mutableStateOf("") }
    var originalSystemPrompt by rememberSaveable { mutableStateOf("") }
    var selectedSets by rememberSaveable { mutableStateOf<List<String>>(emptyList()) }
    var availableSets by remember(sourceKey) { mutableStateOf<List<com.nola.data.local.ToolsetDef>>(emptyList()) }
    LaunchedEffect(sourceKey) {
        if (editorScope?.remote == false) {
            try { availableSets = loadSets() }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (failure: Exception) { error = failure.localizedMessage }
        }
    }
    var selectedTools by rememberSaveable { mutableStateOf<List<String>>(emptyList()) }
    var originalSelectedTools by rememberSaveable { mutableStateOf<List<String>>(emptyList()) }
    var subagentCallable by rememberSaveable { mutableStateOf(true) }
    var originalSubagentCallable by rememberSaveable { mutableStateOf(true) }
    var searchQuery by rememberSaveable { mutableStateOf("") }
    var actionsID by remember { mutableStateOf<String?>(null) }
    val context = LocalContext.current
    val models = (if (editorScope?.remote == true) editorScope!!.models else state.availableModels + listOfNotNull(state.currentModel))
        .filter { it.source == ModelInfo.ModelSource.Local ||
            (it.source == ModelInfo.ModelSource.Cloud && !it.profileId.isNullOrBlank()) }
        .distinctBy { it.source to it.selectionId }
    val selectedModel = models.firstOrNull { "${it.source}:${it.selectionId}" == modelID }
        ?: if (editingID == null) state.currentModel?.takeIf { it in models } ?: models.firstOrNull()
        else if (!modelSelectionTouched) models.firstOrNull {
            com.nola.data.repository.conversationModelIdentity(it) == originalModelSelection
        } else null
    val effectiveModel = selectedModel.takeUnless { inheritModel }
    LaunchedEffect(editorScope, inheritModel, effectiveModel?.source, effectiveModel?.selectionId, effectiveModel?.profileRevision) {
        declaredEfforts = emptyList()
        val source = editorScope
        val readable = if (source?.remote == true) (if (inheritModel) source.defaultProfileId else effectiveModel?.profileId)?.let { source.efforts[it] }.orEmpty()
            else if (inheritModel) dataSource.expertDefaultReasoningEfforts()
            else effectiveModel?.let { model -> dataSource.reasoningEfforts(model) }.orEmpty()
        declaredEfforts = readable.filter { it in listOf("none", "minimal", "low", "medium", "high", "xhigh", "max") }.distinct()
    }
    var baselineSnapshot by rememberSaveable { mutableStateOf("") }
    var showDiscardConfirm by remember { mutableStateOf(false) }
    fun editorSnapshot(): String = listOf(
        name, description, effort, inheritModel.toString(), modelID.orEmpty(), templateID.orEmpty(),
        draftColorKey, systemPrompt, selectedSets.joinToString(","), selectedTools.joinToString(","), subagentCallable.toString(),
        executorJSON.orEmpty(), resetModelParameters.orEmpty(),
    ).joinToString("\u0000")
    fun editAgent(agent: PersistentAgent) {
        editorOwnerKey = sourceKey
        resetModelParameters = null
        executorJSON = (agent.defaults["expertExecutor"] as? JsonObject)?.toString()
        editingID = agent.id; name = agent.name; description = agent.description
        originalModelSelection = agent.defaults["modelSelectionID"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.content
        inheritModel = originalModelSelection == null
        modelID = models.firstOrNull { com.nola.data.repository.conversationModelIdentity(it) == originalModelSelection }
            ?.let { "${it.source}:${it.selectionId}" }
        modelSelectionTouched = false; modelMenu = false
        originalTemplateSelection = agent.defaults["selectedPromptTemplateID"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.content
        effort = agent.defaults["expertReasoningEffort"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.content ?: "automatic"
        val loadedPrompt = agent.defaults["systemPrompt"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.contentOrNull.orEmpty()
        systemPrompt = loadedPrompt; originalSystemPrompt = loadedPrompt
        val loadedTools = (agent.defaults["allowedTools"] as? JsonArray)
            ?.mapNotNull { it.jsonPrimitive.contentOrNull?.trim()?.takeIf(String::isNotEmpty) }
            .orEmpty()
        selectedSets = (agent.defaults["toolsetIds"] as? JsonArray).orEmpty().mapNotNull { it.jsonPrimitive.contentOrNull }
        selectedTools = loadedTools; originalSelectedTools = loadedTools
        val loadedSubagent = agent.defaults["subagentCallable"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.booleanOrNull ?: true
        subagentCallable = loadedSubagent; originalSubagentCallable = loadedSubagent
        draftColorKey = context.getSharedPreferences("nola.expert-presentation", android.content.Context.MODE_PRIVATE)
            .getString("agent.${agent.id}.bubble-color", null) ?: ExpertBubbleColor.Blue.key
        templateID = originalTemplateSelection; templateSelectionTouched = false; templateMenu = false; editing = true
        baselineSnapshot = editorSnapshot()
    }
    fun perform(action: suspend () -> Unit) {
        if (busy) return
        busy = true; error = null
        scope.launch {
            try { action() }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (failure: Exception) { error = failure.localizedMessage ?: failure.toString() }
            finally { busy = false }
        }
    }
    suspend fun loadCatalog() {
        catalogReady = false
        val sourceModels = dataSource.expertEditorScope()
        directory = dataSource.directory(state.conversationId, sourceModels.storeEpoch)
        editorScope = sourceModels
        val roleCatalog = try { dataSource.roleTemplates(state.conversationId, sourceModels.storeEpoch) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { throw IllegalStateException(catalogUnavailableMessage) }
        roles = roleCatalog.templates
        supportsExecutors = roleCatalog.features.externalExpertExecutors
        catalogReady = true
        try { templateCatalog = dataSource.readableExpertTemplates(); templateCatalogFailed = false }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { templateCatalogFailed = true }
    }
    LaunchedEffect(state.conversationId, state.executionHostBinding) { perform { loadCatalog() } }
    fun back() {
        if (editing) {
            finishTextEntry()
            if (editorSnapshot() != baselineSnapshot) showDiscardConfirm = true
            else { editing = false; editingID = null }
        } else onBack()
    }
    if (showDiscardConfirm) {
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { showDiscardConfirm = false },
            title = { Text(stringResource(R.string.scheduled_discard_title)) },
            text = { Text(stringResource(R.string.ui_unsaved_changes)) },
            confirmButton = {
                Button(
                    onClick = { showDiscardConfirm = false; editing = false; editingID = null },
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaDestructiveButtonColors(),
                    border = com.nola.ui.components.nolaDestructiveButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) {
                    Text(stringResource(R.string.scheduled_discard_changes))
                }
            },
            dismissButton = {
                TextButton(onClick = { showDiscardConfirm = false }) { Text(stringResource(R.string.scheduled_keep_editing)) }
            },
        )
    }
    BackHandler { if (!busy) back() }
    directory?.agents?.firstOrNull { it.id == colorID }?.let {
        ExpertBubbleColorEditor(it.id, it.name, onDismiss = { colorID = null })
    }
    val startCreateExpert: () -> Unit = {
        editingID = null; executorJSON = null; newAgentID = java.util.UUID.randomUUID().toString()
        name = ""; description = ""; effort = "automatic"; inheritModel = true; modelID = null
        originalModelSelection = null; resetModelParameters = null; modelSelectionTouched = false
        modelMenu = false; templateID = null; originalTemplateSelection = null
        templateSelectionTouched = false; templateMenu = false; draftColorKey = ExpertBubbleColor.Blue.key
        systemPrompt = ""; originalSystemPrompt = ""
        selectedSets = emptyList()
        selectedTools = emptyList(); originalSelectedTools = emptyList()
        subagentCallable = true; originalSubagentCallable = true
        editorOwnerKey = sourceKey; editing = true
        baselineSnapshot = editorSnapshot()
    }
    val startCreateFromRole: (ExpertRoleTemplate, ExpertBubbleColor) -> Unit = { role, suggestedColor ->
        editingID = null; executorJSON = null; newAgentID = java.util.UUID.randomUUID().toString()
        name = expertRoleText(role.name, language)
        description = expertRoleText(role.description, language)
        effort = "automatic"; inheritModel = true; modelID = null
        originalModelSelection = null; resetModelParameters = null; modelSelectionTouched = false
        modelMenu = false; templateID = role.id; originalTemplateSelection = null
        templateSelectionTouched = true; templateMenu = false; draftColorKey = suggestedColor.key
        systemPrompt = role.prompt; originalSystemPrompt = ""
        selectedSets = emptyList()
        selectedTools = role.toolPack.tools; originalSelectedTools = emptyList()
        subagentCallable = true; originalSubagentCallable = true
        editorOwnerKey = sourceKey; editing = true
        baselineSnapshot = editorSnapshot()
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .then(if (!isFullScreen) Modifier.navigationBarsPadding() else Modifier)
            .imePadding()
    ) {
        NolaTopAppBar(
            title = stringResource(R.string.expert_manage),
            subtitle = stringResource(if (editorScope?.remote == true) R.string.expert_manage_source_host else R.string.expert_manage_source_local),
            onBack = { if (!busy) back() },
        ) {
            if (!editing) {
                IconButton(
                    onClick = startCreateExpert,
                    enabled = !busy && catalogReady && directory != null,
                    modifier = Modifier.testTag("expert.create"),
                ) {
                    Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.room_create_agent))
                }
            }
        }
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .then(if (isFullScreen || editing) Modifier.weight(1f, fill = isFullScreen) else Modifier)
                .padding(horizontal = 20.dp, vertical = 8.dp)
                .then(if (editing) Modifier.verticalScroll(rememberScrollState()) else Modifier),
            verticalArrangement = if (editing) Arrangement.spacedBy(12.dp) else Arrangement.Top
        ) {
        error?.let {
            Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(vertical = 8.dp))
            TextButton(enabled = !busy, onClick = { perform { loadCatalog() } }) { Text(stringResource(R.string.common_refresh)) }
        }
        Box(Modifier.fillMaxWidth().height(4.dp)) {
            if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        }
        if (editing) {
            val darkAppearance = MaterialTheme.colorScheme.background.luminance() < 0.5f
            val draftColor = ExpertBubbleColor.fromKey(draftColorKey)
            val previewTitle = name.trim().ifEmpty { stringResource(R.string.room_create_agent) }
            val previewInitial = previewTitle.firstOrNull()?.uppercaseChar()?.toString() ?: "E"
            val previewRoleLabel = templateID?.let { id ->
                roles.firstOrNull { it.id == id }?.let { expertRoleText(it.name, language) }
                    ?: templateCatalog?.templates?.firstOrNull { it.id == id }?.name
            }
            if (editorOwnerKey != null && editorOwnerKey != sourceKey) Text(stringResource(R.string.expert_editor_source_changed), color = MaterialTheme.colorScheme.error)
            // Live Identity & Bubble Color Preview Card
            Surface(
                shape = RoundedCornerShape(18.dp),
                color = MaterialTheme.colorScheme.surface,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(12.dp))
                            .background(draftColor.background(darkAppearance))
                            .border(0.75.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(12.dp))
                            .padding(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(44.dp)
                                .clip(RoundedCornerShape(12.dp))
                                .background(MaterialTheme.colorScheme.surface.copy(alpha = 0.72f))
                                .border(0.75.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(12.dp)),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                previewInitial,
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                        }
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(3.dp),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(
                                    previewTitle,
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = FontWeight.SemiBold,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                if (!previewRoleLabel.isNullOrBlank()) {
                                    NolaBadge(text = previewRoleLabel, tint = MaterialTheme.colorScheme.primary)
                                }
                            }
                            Text(
                                description.trim().ifEmpty { stringResource(R.string.expert_color_preview) },
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    @OptIn(ExperimentalLayoutApi::class)
                    FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(0.dp),
                        horizontalArrangement = Arrangement.spacedBy(0.dp),
                    ) {
                        ExpertBubbleColor.entries.forEach { swatch ->
                            val selectedSwatch = swatch == draftColor
                            Box(
                                modifier = Modifier
                                    .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                                    .clickable(enabled = !busy) { draftColorKey = swatch.key }
                                    .testTag("expert.editor.color.${swatch.key}"),
                                contentAlignment = Alignment.Center,
                            ) {
                              Box(
                                modifier = Modifier
                                    .size(28.dp)
                                    .clip(CircleShape)
                                    .background(swatch.background(darkAppearance))
                                    .border(
                                        width = if (selectedSwatch) 2.dp else 0.75.dp,
                                        color = if (selectedSwatch) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
                                        shape = CircleShape,
                                    ),
                                contentAlignment = Alignment.Center,
                              ) {
                                if (selectedSwatch) {
                                    Icon(
                                        Icons.Filled.Check,
                                        contentDescription = stringResource(swatch.label),
                                        tint = MaterialTheme.colorScheme.primary,
                                        modifier = Modifier.size(14.dp),
                                    )
                                }
                              }
                            }
                        }
                    }
                }
            }
            OutlinedTextField(name, { name = it }, enabled = !busy,
                label = { Text(stringResource(R.string.room_agent_name)) },
                shape = RoundedCornerShape(12.dp),
                modifier = Modifier.fillMaxWidth().testTag("expert.editor.name"))
            OutlinedTextField(description, { description = it }, enabled = !busy,
                label = { Text(stringResource(R.string.room_agent_description)) },
                shape = RoundedCornerShape(12.dp),
                minLines = 2,
                maxLines = 4,
                modifier = Modifier.fillMaxWidth().testTag("expert.editor.description"))
            if (executors.isNotEmpty() || executor != null) Box(Modifier.fillMaxWidth()) {
                NolaDropdownBar(value = backend?.displayName ?: executorKind ?: "Nola", expanded = executorMenu,
                    label = stringResource(R.string.chat_execution_unit), onClick = { finishTextEntry(); executorMenu = true },
                    enabled = !busy, modifier = Modifier.testTag("expert.editor.executor"))
                DropdownMenu(executorMenu, onDismissRequest = { executorMenu = false }) {
                    DropdownMenuItem(text = { Text("Nola") }, onClick = { executorJSON = null; executorMenu = false })
                    executors.forEach { option ->
                        DropdownMenuItem(text = { Text(option.displayName) }, enabled = option.availability == "available",
                            onClick = { if (backend?.id != option.id) executorJSON = expertExecutorBinding(option.id).toString(); executorMenu = false })
                    }
                }
            }
            if (executor != null) Box(Modifier.fillMaxWidth()) {
                val model = executor["model"]?.jsonPrimitive?.contentOrNull
                val provider = executor["model_provider"]?.jsonPrimitive?.contentOrNull
                val selection = backend?.models?.firstOrNull { it.id == model && (backend.id != "codex" || it.providerId == provider) }
                fun label(option: com.nola.data.remote.dto.ExecutionBackendModelDto) =
                    listOfNotNull(option.displayName, option.providerId?.takeIf { backend?.id == "codex" }).joinToString(" · ")
                val savedLabel = listOfNotNull(model, provider).joinToString(" · ")
                NolaDropdownBar(value = stringResource(R.string.room_agent_model, selection?.let(::label)
                    ?: savedLabel.ifEmpty { stringResource(R.string.chat_use_model_default) }),
                    expanded = executorModelMenu, onClick = { finishTextEntry(); executorModelMenu = true },
                    enabled = !busy && backend?.availability == "available", modifier = Modifier.testTag("expert.editor.executor.model"))
                DropdownMenu(executorModelMenu, onDismissRequest = { executorModelMenu = false }) {
                    if (backend != null) {
                        DropdownMenuItem(text = { Text(stringResource(R.string.chat_use_model_default)) },
                            onClick = { executorJSON = expertExecutorBinding(backend.id).toString(); executorModelMenu = false })
                        backend.models.forEach { option -> DropdownMenuItem(text = { Text(label(option)) },
                            onClick = { executorJSON = expertExecutorBinding(backend.id, option).toString(); executorModelMenu = false }) }
                    }
                }
            }
            if (executor == null) Box(Modifier.fillMaxWidth()) {
                val modelValue = if (inheritModel) {
                    stringResource(R.string.expert_follow_app_default_model)
                } else {
                    selectedModel?.name
                        ?: originalModelSelection?.let { stringResource(R.string.expert_model_unavailable, it) }
                        ?: stringResource(R.string.chat_no_model_selected)
                }
                NolaDropdownBar(
                    value = stringResource(R.string.room_agent_model, modelValue),
                    expanded = modelMenu,
                    onClick = { finishTextEntry(); modelMenu = true },
                    enabled = !busy,
                    modifier = Modifier.testTag("expert.editor.model")
                )
                DropdownMenu(modelMenu, onDismissRequest = { modelMenu = false }) {
                    DropdownMenuItem(text = { Text(stringResource(R.string.expert_follow_app_default_model)) }, onClick = { inheritModel = true; modelSelectionTouched = true; modelMenu = false })
                    models.forEach { model -> DropdownMenuItem(text = { Text(model.name) }, onClick = {
                        inheritModel = false; modelID = "${model.source}:${model.selectionId}"; modelSelectionTouched = true; modelMenu = false
                    }) }
                }
            }
            val parameterKey = effectiveModel?.let { com.nola.data.repository.conversationModelIdentity(it) }
            val savedOverrides = directory?.agents?.singleOrNull { it.id == editingID }?.defaults?.get("modelOverrides") as? JsonObject
            if (executor == null && parameterKey != null && (savedOverrides?.get(parameterKey) as? JsonObject)?.isNotEmpty() == true) {
                TextButton(
                    onClick = { resetModelParameters = parameterKey },
                    enabled = !busy && resetModelParameters != parameterKey,
                    modifier = Modifier.testTag("expert.editor.reset-model-parameters"),
                ) { Text(stringResource(R.string.chat_use_model_default)) }
            }
            if (roles.isNotEmpty()) {
                LazyRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    items(roles, key = { it.id }) { role ->
                        val selectedRole = templateID == role.id
                        FilterChip(
                            selected = selectedRole,
                            enabled = !busy,
                            shape = RoundedCornerShape(999.dp),
                            colors = com.nola.ui.components.nolaChoiceChipColors(),
                            border = com.nola.ui.components.nolaChoiceChipBorder(enabled = !busy, selected = selectedRole),
                            onClick = {
                                finishTextEntry()
                                templateID = role.id
                                templateSelectionTouched = true
                                if (name.isBlank()) name = expertRoleText(role.name, language)
                                if (description.isBlank()) description = expertRoleText(role.description, language)
                                systemPrompt = role.prompt
                                selectedTools = role.toolPack.tools
                            },
                            label = { Text(expertRoleText(role.name, language), maxLines = 1) },
                        )
                    }
                }
            }
            Box(Modifier.fillMaxWidth()) {
                val selectedName = templateID?.let { id -> roles.firstOrNull { it.id == id }?.let { expertRoleText(it.name, language) }
                    ?: templateCatalog?.templates?.firstOrNull { it.id == id }?.name }
                val currentTemplateID = templateID
                val templateValue = if (currentTemplateID == null) {
                    stringResource(R.string.expert_template_default)
                } else {
                    selectedName ?: stringResource(R.string.expert_template_unavailable, currentTemplateID)
                }
                NolaDropdownBar(
                    value = stringResource(R.string.expert_template_label, templateValue),
                    expanded = templateMenu,
                    onClick = { finishTextEntry(); templateMenu = true },
                    enabled = !busy,
                    modifier = Modifier.testTag("expert.editor.template")
                )
                DropdownMenu(templateMenu, onDismissRequest = { templateMenu = false }) {
                    DropdownMenuItem(text = { Text(stringResource(R.string.expert_template_default)) }, onClick = {
                        templateID = null; templateSelectionTouched = true; templateMenu = false
                    })
                    roles.forEach { role ->
                        DropdownMenuItem(text = { Text(expertRoleText(role.name, language)) },
                            modifier = Modifier.testTag("expert.template.${role.id}"), onClick = {
                                templateID = role.id; templateSelectionTouched = true; templateMenu = false
                                systemPrompt = role.prompt
                                selectedTools = role.toolPack.tools
                            })
                    }
                    templateCatalog?.templates?.filter { item -> roles.none { it.id == item.id } }?.forEach { template ->
                        DropdownMenuItem(text = { Text(template.name) }, modifier = Modifier.testTag("expert.template.${template.id}"), onClick = {
                            templateID = template.id; templateSelectionTouched = true; templateMenu = false
                        })
                    }
                    if (templateCatalogFailed) DropdownMenuItem(text = { Text(stringResource(R.string.expert_template_catalog_unavailable)) },
                        onClick = {}, enabled = false)
                }
            }
            if (executor == null) Box(Modifier.fillMaxWidth()) {
                NolaDropdownBar(
                    value = reasoningEffortLabel(effort),
                    expanded = effortMenu,
                    onClick = { finishTextEntry(); effortMenu = true },
                    enabled = !busy,
                    label = stringResource(R.string.models_reasoning_effort),
                    modifier = Modifier.testTag("expert.editor.effort")
                )
                DropdownMenu(effortMenu, onDismissRequest = { effortMenu = false }) {
                    (listOf("automatic") + declaredEfforts).distinct().forEach { value ->
                        DropdownMenuItem(text = { Text(reasoningEffortLabel(value)) }, onClick = { effort = value; effortMenu = false },
                            modifier = Modifier.testTag("expert.effort.$value"))
                    }
                }
            }
            if (executor == null && effort != "automatic" && effort !in declaredEfforts) Text(stringResource(R.string.expert_effort_unavailable),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            val activeRoleTemplate = roles.firstOrNull { it.id == templateID }
            // Editable System Prompt
            Column(verticalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.fillMaxWidth()) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        stringResource(R.string.expert_role_prompt),
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                    )
                    if (activeRoleTemplate != null && systemPrompt != activeRoleTemplate.prompt) {
                        TextButton(
                            onClick = { systemPrompt = activeRoleTemplate.prompt },
                            enabled = !busy,
                        ) { Text(stringResource(R.string.common_refresh)) }
                    }
                }
                OutlinedTextField(
                    value = systemPrompt,
                    onValueChange = { systemPrompt = it },
                    enabled = !busy,
                    minLines = 3,
                    maxLines = 7,
                    shape = RoundedCornerShape(12.dp),
                    placeholder = { Text(stringResource(R.string.expert_role_prompt)) },
                    modifier = Modifier.fillMaxWidth().testTag("expert.editor.prompt"),
                )
            }

            if (editorScope?.remote == false && (availableSets.isNotEmpty() || selectedSets.isNotEmpty())) {
                Text(stringResource(R.string.toolset_ui_sets), style = MaterialTheme.typography.titleSmall)
                (availableSets.map { it.id } + selectedSets).distinct().forEach { id ->
                    val item = availableSets.find { it.id == id }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        androidx.compose.material3.Checkbox(id in selectedSets, { enabled ->
                            selectedSets = if (enabled) selectedSets + id else selectedSets - id
                        }, enabled = !busy)
                        Text((item?.localizedTitle() ?: stringResource(R.string.toolset_ui_unavailable) + " · " + id) +
                            if (item?.readOnlyOnly == true) " · " + stringResource(R.string.custom_tools_badge_read_only) else "")
                    }
                }
                Text(stringResource(R.string.toolset_ui_strict), style = MaterialTheme.typography.bodySmall)
            }

            var showTools by rememberSaveable(editingID) { mutableStateOf(false) }
            TextButton(onClick = { showTools = !showTools }) {
                Text(stringResource(R.string.toolset_ui_advanced) + " · " +
                    stringResource(R.string.expert_role_tools) + " (" + selectedTools.size + ")")
            }
            if (showTools) {
                // Interactive Tool Suite Selector
                val toolLocale = LocalConfiguration.current.locales[0]
                val availableToolIds = remember(activeRoleTemplate, selectedTools) {
                    (ANDROID_EXPERT_STANDARD_TOOLS + (activeRoleTemplate?.toolPack?.tools.orEmpty()) + selectedTools).distinct()
                }
                Surface(
                    shape = RoundedCornerShape(18.dp),
                    color = MaterialTheme.colorScheme.surface,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = if (selectedTools.isEmpty()) stringResource(R.string.expert_role_tools)
                                else "${stringResource(R.string.expert_role_tools)} (${selectedTools.size})",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                            )
                            if (selectedTools.isNotEmpty()) {
                                TextButton(
                                    onClick = { selectedTools = emptyList() },
                                    enabled = !busy,
                                ) { Text(stringResource(R.string.expert_template_default)) }
                            }
                        }
                        LazyRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            items(availableToolIds, key = { it }) { toolId ->
                                val checked = toolId in selectedTools
                                FilterChip(
                                    selected = checked,
                                    enabled = !busy,
                                    shape = RoundedCornerShape(999.dp),
                                    colors = com.nola.ui.components.nolaChoiceChipColors(),
                                    border = com.nola.ui.components.nolaChoiceChipBorder(enabled = !busy, selected = checked),
                                    onClick = {
                                        finishTextEntry()
                                        selectedTools = if (checked) selectedTools - toolId else selectedTools + toolId
                                    },
                                    leadingIcon = if (checked) {
                                        { Icon(Icons.Filled.Check, contentDescription = null, modifier = Modifier.size(15.dp)) }
                                    } else null,
                                    label = { Text(BuiltinToolNames.label(toolId, null, toolLocale) ?: toolId, maxLines = 1) },
                                    modifier = Modifier.testTag("expert.editor.tool.$toolId"),
                                )
                            }
                        }
                    }
                }
            }

            // Callable as Subagent Switch
            Surface(
                shape = RoundedCornerShape(18.dp),
                color = MaterialTheme.colorScheme.surface,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = stringResource(R.string.expert_subagent_callable_title),
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = stringResource(R.string.expert_role_next_introduction),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    com.nola.ui.components.NolaSwitch(
                        checked = subagentCallable,
                        onCheckedChange = { subagentCallable = it },
                        enabled = !busy,
                        modifier = Modifier.testTag("expert.editor.subagent"),
                    )
                }
            }
        } else {
            val agents = directory?.agents.orEmpty()
            val darkAppearance = MaterialTheme.colorScheme.background.luminance() < 0.5f
            val needle = searchQuery.trim()
            val filteredAgents = remember(agents, needle) {
                if (needle.isEmpty()) agents
                else agents.filter {
                    it.name.contains(needle, ignoreCase = true) || it.description.contains(needle, ignoreCase = true)
                }
            }
            val filteredRoles = remember(roles, needle, language) {
                if (needle.isEmpty()) roles
                else roles.filter {
                    expertRoleText(it.name, language).contains(needle, ignoreCase = true) ||
                        expertRoleText(it.description, language).contains(needle, ignoreCase = true)
                }
            }

            val existingNames = remember(agents) {
                agents.map { it.name.trim().lowercase() }.toSet()
            }
            val unaddedRoles = remember(filteredRoles, existingNames, language) {
                filteredRoles.filter { role ->
                    val localized = expertRoleText(role.name, language).trim().lowercase()
                    val english = expertRoleText(role.name, "en").trim().lowercase()
                    localized !in existingNames && english !in existingNames
                }
            }

            if (agents.isNotEmpty() || roles.isNotEmpty()) {
                com.nola.ui.components.NolaListSearch(
                    searchQuery, stringResource(R.string.common_search), { searchQuery = it },
                    onSearch = { focusManager.clearFocus() },
                    onClear = { searchQuery = "" },
                    modifier = Modifier.padding(bottom = 12.dp),
                )
            }

            if (unaddedRoles.isNotEmpty() && catalogReady && directory != null) {
                LazyRow(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    contentPadding = PaddingValues(end = 8.dp),
                    modifier = Modifier.fillMaxWidth().padding(bottom = 14.dp),
                ) {
                    itemsIndexed(unaddedRoles, key = { _, r -> r.id }) { idx, role ->
                        val tint = ExpertBubbleColor.entries[idx % ExpertBubbleColor.entries.size]
                        val roleTitle = expertRoleText(role.name, language)
                        val roleDesc = expertRoleText(role.description, language)
                        Surface(
                            shape = RoundedCornerShape(18.dp),
                            color = MaterialTheme.colorScheme.surface,
                            modifier = Modifier
                                .width(224.dp)
                                .clickable(enabled = !busy) { startCreateFromRole(role, tint) }
                                .testTag("expert.starter.${role.id}"),
                        ) {
                            Column(
                                modifier = Modifier.padding(12.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(28.dp)
                                            .clip(RoundedCornerShape(8.dp))
                                            .background(tint.background(darkAppearance))
                                            .border(0.5.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(8.dp)),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Text(
                                            roleTitle.firstOrNull()?.uppercaseChar()?.toString() ?: "R",
                                            style = MaterialTheme.typography.labelMedium,
                                            fontWeight = FontWeight.SemiBold,
                                        )
                                    }
                                    Text(
                                        roleTitle,
                                        style = MaterialTheme.typography.labelLarge,
                                        fontWeight = FontWeight.SemiBold,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Icon(
                                        Icons.Filled.Add,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.primary,
                                        modifier = Modifier.size(16.dp),
                                    )
                                }
                                Text(
                                    roleDesc,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }
            }

            if (directory != null && filteredAgents.isEmpty() && !busy && needle.isNotEmpty() && agents.isNotEmpty()) {
                NolaEmptyState(
                    icon = Icons.Filled.Search,
                    title = stringResource(R.string.chat_no_matching_experts),
                )
            } else if (directory != null && filteredAgents.isEmpty() && !busy) {
                NolaEmptyState(
                    icon = Icons.Filled.Person,
                    title = stringResource(R.string.expert_empty_title),
                    message = stringResource(R.string.expert_empty_message),
                    action = if (catalogReady) {
                        {
                            Button(
                                onClick = startCreateExpert,
                                shape = CircleShape,
                                colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                                border = com.nola.ui.components.nolaPrimaryButtonBorder(),
                                elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                                contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp),
                                modifier = Modifier.heightIn(min = 48.dp),
                            ) {
                                Text(stringResource(R.string.room_create_agent))
                            }
                        }
                    } else null,
                )
            } else {
                LazyColumn(
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = (if (isFullScreen) Modifier.weight(1f) else Modifier.heightIn(max = 420.dp))
                        .fillMaxWidth()
                        .testTag("expert.directory.list")
                ) {
                    items(filteredAgents, key = PersistentAgent::id) { agent ->
                        val bubbleColor = rememberExpertBubbleColor(agent.id)
                        val initial = agent.name.trim().firstOrNull()?.uppercaseChar()?.toString() ?: "E"
                        val roleId = agent.defaults["selectedPromptTemplateID"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.contentOrNull
                        val roleLabel = roleId?.let { id ->
                            roles.firstOrNull { it.id == id }?.let { expertRoleText(it.name, language) }
                                ?: templateCatalog?.templates?.firstOrNull { it.id == id }?.name
                        }
                        Surface(
                            color = Color.Transparent,
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("expert.row.${agent.id}")
                                .clickable(enabled = !busy && catalogReady) {
                                    editAgent(agent)
                                },
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(42.dp)
                                        .clip(RoundedCornerShape(12.dp))
                                        .background(bubbleColor.background(darkAppearance))
                                        .border(0.75.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(12.dp)),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(
                                        initial,
                                        style = MaterialTheme.typography.titleMedium,
                                        fontWeight = FontWeight.SemiBold,
                                        color = MaterialTheme.colorScheme.onSurface,
                                    )
                                }
                                Column(
                                    modifier = Modifier.weight(1f),
                                    verticalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    ) {
                                        Text(
                                            agent.name,
                                            style = MaterialTheme.typography.titleSmall,
                                            fontWeight = FontWeight.SemiBold,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        if (agent.availability == "archived") {
                                            NolaBadge(
                                                text = stringResource(R.string.expert_archived),
                                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                    }
                                    if (!roleLabel.isNullOrBlank()) {
                                        NolaBadge(text = roleLabel, tint = MaterialTheme.colorScheme.primary)
                                    }
                                    if (agent.description.isNotBlank()) {
                                        Text(
                                            agent.description,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 2,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                                Box {
                                    IconButton(
                                        onClick = { actionsID = agent.id },
                                        enabled = !busy,
                                        modifier = Modifier.sizeIn(minWidth = 44.dp, minHeight = 44.dp).testTag("expert.actions.${agent.id}"),
                                    ) {
                                        Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.expert_actions, agent.name))
                                    }
                                    DropdownMenu(expanded = actionsID == agent.id, onDismissRequest = { actionsID = null }) {
                                        DropdownMenuItem(text = { Text(stringResource(R.string.expert_color_action)) }, onClick = {
                                            actionsID = null; colorID = agent.id
                                        }, enabled = !busy)
                                        val archived = agent.availability == "archived"
                                        val conflictMessage = stringResource(R.string.expert_conflict_refresh)
                                        DropdownMenuItem(text = { Text(stringResource(if (archived) R.string.expert_restore else R.string.expert_archive)) },
                                            modifier = Modifier.testTag("expert.availability.${agent.id}"),
                                            enabled = !busy && agent.availability in setOf("active", "archived"), onClick = {
                                                actionsID = null
                                                perform {
                                                    val snapshot = directory ?: return@perform
                                                    val original = snapshot.agents.firstOrNull { it.id == agent.id } ?: return@perform
                                                    check(original.revision == agent.revision && original.availability == agent.availability) {
                                                        conflictMessage
                                                    }
                                                    directory = dataSource.updateAgent(
                                                        state.conversationId,
                                                        editorScope?.storeEpoch,
                                                        original.copy(availability = if (archived) "active" else "archived"),
                                                        original.name,
                                                        original.description,
                                                        snapshot,
                                                    )
                                                    dataSource.refreshConversationExperts(restoreSelection = false)
                                                }
                                            })
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        }
        if (editing) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                OutlinedButton(
                    onClick = { back() },
                    enabled = !busy,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.heightIn(min = 48.dp).testTag("expert.editor.cancel"),
                ) { Text(stringResource(R.string.common_cancel)) }
                val saveExpertEnabled = !busy && catalogReady && name.isNotBlank() && directory != null &&
                    (editorOwnerKey == null || editorOwnerKey == sourceKey) &&
                    (executor != null || effort == "automatic" || effort in declaredEfforts) &&
                    (!modelSelectionTouched || inheritModel || selectedModel != null) &&
                    (editingID != null || inheritModel || selectedModel != null)
                Button(
                    enabled = saveExpertEnabled,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                    border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = saveExpertEnabled),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("expert.editor.save"),
                    onClick = { perform {
                        val snapshot = directory ?: return@perform
                        check(editorOwnerKey == null || editorOwnerKey == sourceKey) { sourceChangedMessage }
                        val original = editingID?.let { id -> snapshot.agents.firstOrNull { it.id == id } }
                        check(!modelSelectionTouched || inheritModel || selectedModel != null) {
                            selectedModelUnavailableMessage
                        }
                        val desiredModel = if (inheritModel) null else selectedModel?.let { com.nola.data.repository.conversationModelIdentity(it) }
                        val changeModel = if (original == null) !inheritModel else modelSelectionTouched && desiredModel != originalModelSelection
                        val changeTemplate = templateSelectionTouched && templateID != originalTemplateSelection
                        if (changeTemplate && templateID != null) {
                            val currentRoles = dataSource.roleTemplates(state.conversationId, editorScope?.storeEpoch).templates
                            if (currentRoles.none { it.id == templateID }) {
                                val currentCatalog = dataSource.readableExpertTemplates()
                                check(currentCatalog.templates.any { it.id == templateID }) { selectedTemplateUnreadableMessage }
                                templateCatalog = currentCatalog; templateCatalogFailed = false
                            }
                            roles = currentRoles
                        }
                        val modelDefaults = desiredModel?.let { buildJsonObject { put("modelSelectionID", it) } }
                        val merged = mergeExpertEditorDefaults(
                            original = original?.defaults ?: buildJsonObject {},
                            changeModel = changeModel,
                            selectedModel = modelDefaults,
                            changeTemplate = changeTemplate,
                            selectedTemplateId = templateID,
                            reasoningEffort = effort.takeIf { executor == null },
                            changeExecutor = executor != (original?.defaults?.get("expertExecutor") as? JsonObject),
                            executor = executor,
                            resetModelParameters = resetModelParameters?.takeIf { it == desiredModel },
                            changeSystemPrompt = original == null || systemPrompt != originalSystemPrompt,
                            systemPrompt = systemPrompt,
                            changeAllowedTools = original == null || selectedTools != originalSelectedTools,
                            allowedTools = selectedTools,
                            changeSubagentCallable = original == null || subagentCallable != originalSubagentCallable,
                            subagentCallable = subagentCallable,
                        )
                        val defaults = if (editorScope?.remote != false) merged else JsonObject(merged + ("toolsetIds" to
                            JsonArray(selectedSets.map { kotlinx.serialization.json.JsonPrimitive(it) })))
                        val agentID = original?.id ?: newAgentID ?: java.util.UUID.randomUUID().toString().also { newAgentID = it }
                        val attempted = PersistentAgent(agentID, name.trim(), original?.revision ?: 0L,
                            original?.availability ?: "active", defaults, description.trim())
                        directory = try {
                            val next = if (original == null) dataSource.createAgent(
                                state.conversationId, editorScope?.storeEpoch, attempted.name, defaults, snapshot, attempted.description, agentID,
                            ) else dataSource.updateAgent(
                                state.conversationId, editorScope?.storeEpoch, original.copy(defaults = defaults), attempted.name, attempted.description, snapshot,
                            )
                            check(next.agents.any { confirmsExpertDefinition(it, attempted) }) { saveFailedMessage }
                            next
                        } catch (cancelled: CancellationException) { throw cancelled }
                        catch (failure: Exception) {
                            val recovered = try { dataSource.directory(state.conversationId, editorScope?.storeEpoch) }
                            catch (cancelled: CancellationException) { throw cancelled }
                            catch (_: Exception) { null }
                            if (recovered?.agents?.any { confirmsExpertDefinition(it, attempted) } != true) throw failure
                            recovered
                        }
                        saveExpertBubbleColor(context, agentID, ExpertBubbleColor.fromKey(draftColorKey))
                        dataSource.refreshConversationExperts(restoreSelection = false); editing = false; editingID = null
                    } },
                ) { Text(stringResource(R.string.common_save)) }
            }
        }
    }
}

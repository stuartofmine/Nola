// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.ui.components.*
import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.local.OnCoreChange
import com.nola.data.local.ReadableExpertTemplateCatalog
import com.nola.data.local.ToolsetDef
import com.nola.data.remote.dto.ExecutionBackendModelDto
import com.nola.data.repository.AgentDirectory
import com.nola.data.repository.ExpertRoleCatalog
import com.nola.data.repository.ExpertRoleTemplate
import com.nola.data.repository.PersistentAgent
import com.nola.data.repository.conversationModelIdentity
import com.nola.data.repository.expertRoleText
import com.nola.domain.model.ModelInfo
import com.nola.ui.screen.intelligence.localizedTitle
import com.nola.ui.theme.NolaConcepts
import com.nola.ui.theme.NolaIcons
import java.util.UUID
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
    suspend fun readableExpertTemplates(): ReadableExpertTemplateCatalog
    suspend fun expertDefaultReasoningEfforts(): List<String>
    suspend fun reasoningEfforts(model: ModelInfo): List<String>
    suspend fun createAgent(
        conversationId: String?, storeEpoch: String?, name: String, defaults: JsonObject,
        snapshot: AgentDirectory, description: String, agentId: String,
    ): AgentDirectory
    suspend fun updateAgent(
        conversationId: String?, storeEpoch: String?, original: PersistentAgent, name: String,
        description: String, snapshot: AgentDirectory,
    ): AgentDirectory
    fun refreshConversationExperts(restoreSelection: Boolean)
}

/** Directory management only: no room creation or independent chat admission. */
@Composable
internal fun ExpertManagementPanel(viewModel: ChatViewModel, localDirectory: Boolean = false, onBack: () -> Unit) {
    val state = if (localDirectory) {
        val models by remember(viewModel) { viewModel.uiState.map { it.availableModels }.distinctUntilChanged() }.collectAsStateWithLifecycle(emptyList())
        remember(models) { ChatUiState(availableModels = models) }
    } else viewModel.uiState.collectAsStateWithLifecycle().value
    val dataSource = remember(viewModel, localDirectory) {
        object : ExpertManagementDataSource {
            private suspend fun repo(cid: String?, epoch: String?) = if (localDirectory) viewModel.agentRooms else viewModel.expertRoomRepository(cid, epoch)
            override suspend fun expertEditorScope() = if (localDirectory) ChatViewModel.ExpertEditorScope(false, emptyList(), null, emptyMap()) else viewModel.expertEditorScope()
            override suspend fun directory(conversationId: String?, storeEpoch: String?) = withContext(Dispatchers.IO) { repo(conversationId, storeEpoch).directory() }
            override suspend fun roleTemplates(conversationId: String?, storeEpoch: String?) = withContext(Dispatchers.IO) { repo(conversationId, storeEpoch).roleTemplates() }
            override suspend fun readableExpertTemplates() = viewModel.readableExpertTemplates(localDirectory)
            override suspend fun expertDefaultReasoningEfforts() = viewModel.expertDefaultReasoningEfforts()
            override suspend fun reasoningEfforts(model: ModelInfo) = withContext(Dispatchers.IO) { viewModel.reasoningEfforts(model) }
            override suspend fun createAgent(conversationId: String?, storeEpoch: String?, name: String, defaults: JsonObject, snapshot: AgentDirectory, description: String, agentId: String) =
                withContext(Dispatchers.IO) { repo(conversationId, storeEpoch).createAgent(name, defaults, snapshot, description, agentId) }
            override suspend fun updateAgent(conversationId: String?, storeEpoch: String?, original: PersistentAgent, name: String, description: String, snapshot: AgentDirectory) =
                withContext(Dispatchers.IO) { repo(conversationId, storeEpoch).updateAgent(original, name, description, snapshot) }
            override fun refreshConversationExperts(restoreSelection: Boolean) { if (!localDirectory) viewModel.refreshConversationExperts(restoreSelection) }
        }
    }
    ExpertManagementPanel(state, dataSource, viewModel::availableToolsets, isFullScreen = localDirectory, onBack = onBack)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ExpertManagementPanel(
    state: ChatUiState,
    dataSource: ExpertManagementDataSource,
    loadSets: suspend () -> List<ToolsetDef> = { emptyList() },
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
    var inheritModel by rememberSaveable { mutableStateOf(true) }
    var modelID by rememberSaveable { mutableStateOf<String?>(null) }
    var modelSelectionTouched by rememberSaveable { mutableStateOf(false) }
    var resetModelParameters by rememberSaveable { mutableStateOf<String?>(null) }
    var originalModelSelection by rememberSaveable { mutableStateOf<String?>(null) }
    var templateCatalog by remember { mutableStateOf<ReadableExpertTemplateCatalog?>(null) }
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
    var declaredEfforts by remember { mutableStateOf<List<String>>(emptyList()) }
    var templateID by rememberSaveable { mutableStateOf<String?>(null) }
    var originalTemplateSelection by rememberSaveable { mutableStateOf<String?>(null) }
    var templateSelectionTouched by rememberSaveable { mutableStateOf(false) }
    var colorID by rememberSaveable { mutableStateOf<String?>(null) }
    var draftColorKey by rememberSaveable { mutableStateOf(ExpertBubbleColor.Blue.key) }
    var systemPrompt by rememberSaveable { mutableStateOf("") }
    var originalSystemPrompt by rememberSaveable { mutableStateOf("") }
    var selectedSets by rememberSaveable { mutableStateOf<List<String>>(emptyList()) }
    var availableSets by remember(sourceKey) { mutableStateOf<List<ToolsetDef>>(emptyList()) }
    LaunchedEffect(sourceKey) {
        if (editorScope?.remote == false) {
            try { availableSets = loadSets() } catch (c: CancellationException) { throw c } catch (f: Exception) { error = f.localizedMessage }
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
        .filter { it.source == ModelInfo.ModelSource.Local || (it.source == ModelInfo.ModelSource.Cloud && !it.profileId.isNullOrBlank()) }
        .distinctBy { it.source to it.selectionId }
    val selectedModel = models.firstOrNull { "${it.source}:${it.selectionId}" == modelID }
        ?: if (editingID == null) state.currentModel?.takeIf { it in models } ?: models.firstOrNull()
        else if (!modelSelectionTouched) models.firstOrNull { conversationModelIdentity(it) == originalModelSelection } else null
    val effectiveModel = selectedModel.takeUnless { inheritModel }
    LaunchedEffect(editorScope, inheritModel, effectiveModel?.source, effectiveModel?.selectionId, effectiveModel?.profileRevision) {
        declaredEfforts = emptyList()
        val src = editorScope
        val readable = if (src?.remote == true) (if (inheritModel) src.defaultProfileId else effectiveModel?.profileId)?.let { src.efforts[it] }.orEmpty()
            else if (inheritModel) dataSource.expertDefaultReasoningEfforts()
            else effectiveModel?.let { dataSource.reasoningEfforts(it) }.orEmpty()
        declaredEfforts = readable.filter { it in listOf("none", "minimal", "low", "medium", "high", "xhigh", "max") }.distinct()
    }
    var baselineSnapshot by rememberSaveable { mutableStateOf("") }
    var showDiscardConfirm by remember { mutableStateOf(false) }
    fun editorSnapshot(): String = listOf(
        name, description, effort, inheritModel.toString(), modelID.orEmpty(), templateID.orEmpty(),
        draftColorKey, systemPrompt, selectedSets.joinToString(","), selectedTools.joinToString(","),
        subagentCallable.toString(), executorJSON.orEmpty(), resetModelParameters.orEmpty(),
    ).joinToString("\u0000")
    fun editAgent(agent: PersistentAgent) {
        editorOwnerKey = sourceKey; resetModelParameters = null
        executorJSON = (agent.defaults["expertExecutor"] as? JsonObject)?.toString()
        editingID = agent.id; name = agent.name; description = agent.description
        originalModelSelection = agent.defaults["modelSelectionID"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.content
        inheritModel = originalModelSelection == null
        modelID = models.firstOrNull { conversationModelIdentity(it) == originalModelSelection }?.let { "${it.source}:${it.selectionId}" }
        modelSelectionTouched = false
        originalTemplateSelection = agent.defaults["selectedPromptTemplateID"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.content
        effort = agent.defaults["expertReasoningEffort"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.content ?: "automatic"
        val loadedPrompt = agent.defaults["systemPrompt"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.contentOrNull.orEmpty()
        systemPrompt = loadedPrompt; originalSystemPrompt = loadedPrompt
        val loadedTools = (agent.defaults["allowedTools"] as? JsonArray)?.mapNotNull { it.jsonPrimitive.contentOrNull?.trim()?.takeIf(String::isNotEmpty) }.orEmpty()
        selectedSets = (agent.defaults["toolsetIds"] as? JsonArray).orEmpty().mapNotNull { it.jsonPrimitive.contentOrNull }
        selectedTools = loadedTools; originalSelectedTools = loadedTools
        val loadedSubagent = agent.defaults["subagentCallable"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.booleanOrNull ?: true
        subagentCallable = loadedSubagent; originalSubagentCallable = loadedSubagent
        draftColorKey = context.getSharedPreferences("nola.expert-presentation", Context.MODE_PRIVATE)
            .getString("agent.${agent.id}.bubble-color", null) ?: ExpertBubbleColor.Blue.key
        templateID = originalTemplateSelection; templateSelectionTouched = false; editing = true
        baselineSnapshot = editorSnapshot()
    }
    fun perform(action: suspend () -> Unit) {
        if (busy) return
        busy = true; error = null
        scope.launch {
            try { action() } catch (c: CancellationException) { throw c } catch (f: Exception) { error = f.localizedMessage ?: f.toString() } finally { busy = false }
        }
    }
    suspend fun loadCatalog() {
        catalogReady = false
        val src = dataSource.expertEditorScope()
        directory = dataSource.directory(state.conversationId, src.storeEpoch)
        editorScope = src
        val roleCatalog = try { dataSource.roleTemplates(state.conversationId, src.storeEpoch) }
        catch (c: CancellationException) { throw c } catch (_: Exception) { throw IllegalStateException(catalogUnavailableMessage) }
        roles = roleCatalog.templates; supportsExecutors = roleCatalog.features.externalExpertExecutors; catalogReady = true
        try { templateCatalog = dataSource.readableExpertTemplates(); templateCatalogFailed = false }
        catch (c: CancellationException) { throw c } catch (_: Exception) { templateCatalogFailed = true }
    }
    LaunchedEffect(state.conversationId, state.executionHostBinding) { perform { loadCatalog() } }
    // The list follows Core. An open editor saves against the row it was opened from,
    // so the list waits until it closes; otherwise a save could replace a newer edit unseen.
    var changesSeen by remember { mutableStateOf(0) }
    OnCoreChange("agents") { changesSeen++ }
    LaunchedEffect(changesSeen, editing) {
        if (changesSeen == 0 || editing || busy || editorScope?.remote != false) return@LaunchedEffect
        try { directory = dataSource.directory(state.conversationId, editorScope?.storeEpoch) }
        catch (c: CancellationException) { throw c } catch (f: Exception) { error = f.localizedMessage }
    }
    fun back() {
        if (editing) {
            finishTextEntry()
            if (editorSnapshot() != baselineSnapshot) showDiscardConfirm = true else { editing = false; editingID = null }
        } else onBack()
    }
    if (showDiscardConfirm) {
        NolaConfirmDialog(
            stringResource(R.string.scheduled_discard_title), stringResource(R.string.ui_unsaved_changes),
            stringResource(R.string.scheduled_discard_changes), stringResource(R.string.scheduled_keep_editing),
            onDismiss = { showDiscardConfirm = false }, onConfirm = { showDiscardConfirm = false; editing = false; editingID = null },
        )
    }
    BackHandler { if (!busy) back() }
    directory?.agents?.firstOrNull { it.id == colorID }?.let { ExpertBubbleColorEditor(it.id, it.name, onDismiss = { colorID = null }) }
    fun beginCreate(role: ExpertRoleTemplate? = null, suggestedColor: ExpertBubbleColor = ExpertBubbleColor.Blue) {
        editingID = null; executorJSON = null; newAgentID = UUID.randomUUID().toString()
        name = role?.let { expertRoleText(it.name, language) }.orEmpty()
        description = role?.let { expertRoleText(it.description, language) }.orEmpty()
        effort = "automatic"; inheritModel = true; modelID = null; originalModelSelection = null
        resetModelParameters = null; modelSelectionTouched = false
        templateID = role?.id; originalTemplateSelection = null; templateSelectionTouched = role != null
        draftColorKey = suggestedColor.key
        systemPrompt = role?.prompt.orEmpty(); originalSystemPrompt = ""; selectedSets = emptyList()
        selectedTools = role?.toolPack?.tools.orEmpty(); originalSelectedTools = emptyList()
        subagentCallable = true; originalSubagentCallable = true; editorOwnerKey = sourceKey; editing = true
        baselineSnapshot = editorSnapshot()
    }

    Column(Modifier.fillMaxWidth().then(if (!isFullScreen) Modifier.navigationBarsPadding() else Modifier).imePadding()) {
        NolaTopAppBar(
            stringResource(R.string.expert_manage),
            subtitle = stringResource(if (editorScope?.remote == true) R.string.expert_manage_source_host else R.string.expert_manage_source_local),
            onBack = { if (!busy) back() },
        ) {
            if (!editing) {
                IconButton({ beginCreate() }, Modifier.testTag("expert.create"), enabled = !busy && catalogReady && directory != null) {
                    Icon(NolaIcons.Plus, stringResource(R.string.room_create_agent))
                }
            }
        }
        Column(
            modifier = Modifier.fillMaxWidth().then(if (isFullScreen || editing) Modifier.weight(1f, fill = isFullScreen) else Modifier)
                .padding(horizontal = 20.dp, vertical = 8.dp).then(if (editing) Modifier.verticalScroll(rememberScrollState()) else Modifier),
            verticalArrangement = if (editing) Arrangement.spacedBy(12.dp) else Arrangement.Top,
        ) {
            error?.let {
                Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(vertical = 8.dp))
                TextButton({ perform { loadCatalog() } }, enabled = !busy) { Text(stringResource(R.string.common_refresh)) }
            }
            Box(Modifier.fillMaxWidth().height(4.dp)) { if (busy) LinearProgressIndicator(Modifier.fillMaxWidth()) }
            val darkAppearance = MaterialTheme.colorScheme.background.luminance() < 0.5f
            if (editing) {
                val draftColor = ExpertBubbleColor.fromKey(draftColorKey)
                val previewTitle = name.trim().ifEmpty { stringResource(R.string.room_create_agent) }
                val previewRoleLabel = templateID?.let { id ->
                    roles.firstOrNull { it.id == id }?.let { expertRoleText(it.name, language) } ?: templateCatalog?.templates?.firstOrNull { it.id == id }?.name
                }
                if (editorOwnerKey != null && editorOwnerKey != sourceKey) Text(stringResource(R.string.expert_editor_source_changed), color = MaterialTheme.colorScheme.error)
                Surface(shape = RoundedCornerShape(NolaRadius.panel), color = MaterialTheme.colorScheme.surface, modifier = Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        Row(
                            Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.md)).background(draftColor.background(darkAppearance))
                                .border(0.75.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(NolaRadius.md)).padding(12.dp),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Box(
                                Modifier.size(44.dp).clip(RoundedCornerShape(NolaRadius.md)).background(MaterialTheme.colorScheme.surface.copy(alpha = 0.72f))
                                    .border(0.75.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(NolaRadius.md)),
                                contentAlignment = Alignment.Center,
                            ) { Text(previewTitle.firstOrNull()?.uppercaseChar()?.toString() ?: "E", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface) }
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                    Text(previewTitle, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    if (!previewRoleLabel.isNullOrBlank()) NolaBadge(previewRoleLabel, tint = MaterialTheme.colorScheme.primary)
                                }
                                Text(description.trim().ifEmpty { stringResource(R.string.expert_color_preview) }, style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            }
                        }
                        NolaAccentPicker(
                            draftColor.key, !busy, "expert.editor.color",
                            label = { stringResource(ExpertBubbleColor.fromKey(it).label) },
                        ) { draftColorKey = it }
                    }
                }
                NolaTextField(name, { name = it }, Modifier.fillMaxWidth().testTag("expert.editor.name"), enabled = !busy,
                    label = { Text(stringResource(R.string.room_agent_name)) },)
                NolaTextField(description, { description = it }, Modifier.fillMaxWidth().testTag("expert.editor.description"), enabled = !busy,
                    label = { Text(stringResource(R.string.room_agent_description)) }, minLines = 2, maxLines = 4)
                NolaGroup {
                    if (executors.isNotEmpty() || executor != null) {
                        NolaChoiceRow(
                            stringResource(R.string.chat_execution_unit), backend?.id ?: executorKind, listOf<Pair<String?, String>>(null to "Nola") + executors.map { it.id to it.displayName },
                            { id -> executorJSON = id?.let { expertExecutorBinding(it).toString() } }, Modifier.testTag("expert.editor.executor"), enabled = !busy,
                            placeholder = executorKind.orEmpty(), onOpen = ::finishTextEntry,
                            optionEnabled = { id -> id == null || executors.any { it.id == id && it.availability == "available" } },
                        )
                        NolaGroupDivider()
                    }
                    if (executor != null) {
                        val model = executor["model"]?.jsonPrimitive?.contentOrNull; val provider = executor["model_provider"]?.jsonPrimitive?.contentOrNull
                        fun label(opt: ExecutionBackendModelDto) = listOfNotNull(opt.displayName, opt.providerId?.takeIf { backend?.id == "codex" }).joinToString(" · ")
                        fun key(opt: ExecutionBackendModelDto) = "${opt.providerId.takeIf { backend?.id == "codex" }.orEmpty()}/${opt.id}"
                        // A model this computer no longer lists keeps its name instead of reading as the default.
                        NolaChoiceRow(
                            stringResource(R.string.room_agent_model), if (model == null) "" else "${provider.takeIf { backend?.id == "codex" }.orEmpty()}/$model",
                            listOf("" to stringResource(R.string.chat_use_model_default)) + backend?.models.orEmpty().map { key(it) to label(it) },
                            { chosen -> backend?.let { host -> executorJSON = expertExecutorBinding(host.id, host.models.firstOrNull { key(it) == chosen }).toString() } },
                            Modifier.testTag("expert.editor.executor.model"), enabled = !busy && backend?.availability == "available",
                            placeholder = listOfNotNull(model, provider).joinToString(" · "), onOpen = ::finishTextEntry,
                        )
                    } else {
                        val inherited = "" // Never a real choice: profile ids carry their source.
                        NolaChoiceRow(
                            stringResource(R.string.room_agent_model), if (inheritModel) inherited else modelID,
                            listOf<Pair<String?, String>>(inherited to stringResource(R.string.expert_follow_app_default_model)) + models.map { "${it.source}:${it.selectionId}" to it.name },
                            { id -> inheritModel = id == inherited; if (id != inherited) modelID = id; modelSelectionTouched = true },
                            Modifier.testTag("expert.editor.model"), enabled = !busy, onOpen = ::finishTextEntry,
                            placeholder = originalModelSelection?.let { stringResource(R.string.expert_model_unavailable, it) } ?: stringResource(R.string.chat_no_model_selected),
                        )
                        NolaGroupDivider()
                        NolaChoiceRow(
                            stringResource(R.string.models_reasoning_effort), effort, (listOf("automatic") + declaredEfforts).distinct().map { it to reasoningEffortLabel(it) },
                            { effort = it }, Modifier.testTag("expert.editor.effort"), enabled = !busy, optionTag = { "expert.effort.$it" },
                            placeholder = reasoningEffortLabel(effort), onOpen = ::finishTextEntry,
                        )
                    }
                }
                if (executor == null && effort != "automatic" && effort !in declaredEfforts) Text(stringResource(R.string.expert_effort_unavailable),
                    Modifier.padding(horizontal = NolaSpacing.xs), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                val parameterKey = effectiveModel?.let(::conversationModelIdentity)
                val savedOverrides = directory?.agents?.singleOrNull { it.id == editingID }?.defaults?.get("modelOverrides") as? JsonObject
                if (executor == null && parameterKey != null && (savedOverrides?.get(parameterKey) as? JsonObject)?.isNotEmpty() == true) {
                    TextButton({ resetModelParameters = parameterKey }, Modifier.testTag("expert.editor.reset-model-parameters"), enabled = !busy && resetModelParameters != parameterKey) {
                        Text(stringResource(R.string.chat_use_model_default))
                    }
                }
                // Choosing a role fills in its prompt and tools, and the name while that is still empty.
                NolaGroup {
                    val roleIds = roles.mapTo(mutableSetOf()) { it.id }
                    NolaChoiceRow(
                        stringResource(R.string.expert_template_label), templateID,
                        listOf<Pair<String?, String>>(null to stringResource(R.string.expert_template_default)) + roles.map { it.id to expertRoleText(it.name, language) } +
                            templateCatalog?.templates.orEmpty().filter { it.id !in roleIds && (!it.builtin || it.id == templateID) }.map { it.id to it.name },
                        { id ->
                            templateID = id; templateSelectionTouched = true
                            roles.firstOrNull { it.id == id }?.let { role ->
                                if (name.isBlank()) name = expertRoleText(role.name, language)
                                if (description.isBlank()) description = expertRoleText(role.description, language)
                                systemPrompt = role.prompt; selectedTools = role.toolPack.tools
                            }
                        },
                        Modifier.testTag("expert.editor.template"), enabled = !busy, optionTag = { "expert.template.$it" }, onOpen = ::finishTextEntry,
                        placeholder = templateID?.let { stringResource(R.string.expert_template_unavailable, it) }.orEmpty(),
                        detail = if (templateCatalogFailed) stringResource(R.string.expert_template_catalog_unavailable) else null,
                    )
                }
                val activeRoleTemplate = roles.firstOrNull { it.id == templateID }
                Column(verticalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.fillMaxWidth()) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                        Text(stringResource(R.string.expert_role_prompt), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                        if (activeRoleTemplate != null && systemPrompt != activeRoleTemplate.prompt) {
                            TextButton({ systemPrompt = activeRoleTemplate.prompt }, enabled = !busy) { Text(stringResource(R.string.common_refresh)) }
                        }
                    }
                    NolaTextField(systemPrompt, { systemPrompt = it }, Modifier.fillMaxWidth().testTag("expert.editor.prompt"), enabled = !busy,
                        minLines = 3, maxLines = 7, placeholder = { Text(stringResource(R.string.expert_role_prompt)) })
                }
                if (editorScope?.remote == false && (availableSets.isNotEmpty() || selectedSets.isNotEmpty())) {
                    NolaGroup(stringResource(R.string.toolset_ui_sets)) {
                        (availableSets.map { it.id } + selectedSets).distinct().forEachIndexed { index, id ->
                            val item = availableSets.find { it.id == id }
                            if (index > 0) NolaGroupDivider()
                            NolaToggleRow(
                                item?.localizedTitle() ?: stringResource(R.string.toolset_ui_unavailable), id in selectedSets,
                                { on -> finishTextEntry(); selectedSets = if (on) selectedSets + id else selectedSets - id }, enabled = !busy,
                                detail = if (item == null) id else if (item.readOnlyOnly) stringResource(R.string.custom_tools_badge_read_only) else null,
                            )
                        }
                    }
                    Text(
                        stringResource(if (selectedSets.isNotEmpty()) R.string.toolset_ui_strict else R.string.toolset_ui_inherit),
                        Modifier.padding(horizontal = NolaSpacing.xs), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                var showTools by rememberSaveable(editingID) { mutableStateOf(false) }
                NolaGroup {
                    NolaToggleRow(
                        stringResource(R.string.expert_subagent_callable_title), subagentCallable, { subagentCallable = it },
                        Modifier.testTag("expert.editor.subagent"), detail = stringResource(R.string.expert_role_next_introduction), enabled = !busy,
                    )
                    NolaGroupDivider()
                    NolaValueRow(stringResource(R.string.expert_role_tools), selectedTools.size.toString(), { finishTextEntry(); showTools = !showTools }, Modifier.testTag("expert.editor.tools"))
                    if (showTools) {
                        val toolLocale = LocalConfiguration.current.locales[0]
                        val availableToolIds = remember(activeRoleTemplate, selectedTools) { (ANDROID_EXPERT_STANDARD_TOOLS + activeRoleTemplate?.toolPack?.tools.orEmpty() + selectedTools).distinct() }
                        FlowRow(Modifier.padding(start = NolaSpacing.lg, end = NolaSpacing.lg, bottom = NolaSpacing.md), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            availableToolIds.forEach { toolId ->
                                val checked = toolId in selectedTools
                                NolaChoiceFilterChip(
                                    checked, { finishTextEntry(); selectedTools = if (checked) selectedTools - toolId else selectedTools + toolId },
                                    { Text(BuiltinToolNames.label(toolId, null, toolLocale) ?: toolId, maxLines = 1) },
                                    Modifier.testTag("expert.editor.tool.$toolId"), enabled = !busy,
                                )
                            }
                            if (selectedTools.isNotEmpty()) TextButton({ selectedTools = emptyList() }, enabled = !busy) { Text(stringResource(R.string.expert_template_default)) }
                        }
                    }
                }
            } else {
                val agents = directory?.agents.orEmpty()
                val needle = searchQuery.trim()
                val filteredAgents = remember(agents, needle) {
                    if (needle.isEmpty()) agents else agents.filter { it.matches(needle, language) }
                }
                val filteredRoles = remember(roles, needle, language) {
                    if (needle.isEmpty()) roles else roles.filter { expertRoleText(it.name, language).contains(needle, true) || expertRoleText(it.description, language).contains(needle, true) }
                }
                val existingNames = remember(agents) { agents.map { it.name.trim().lowercase() }.toSet() }
                val unaddedRoles = remember(filteredRoles, existingNames, language) {
                    filteredRoles.filter { r -> expertRoleText(r.name, language).trim().lowercase() !in existingNames && expertRoleText(r.name, "en").trim().lowercase() !in existingNames }
                }
                if (agents.isNotEmpty() || roles.isNotEmpty()) {
                    NolaListSearch(searchQuery, stringResource(R.string.common_search), { searchQuery = it },
                        onSearch = { focusManager.clearFocus() }, onClear = { searchQuery = "" }, modifier = Modifier.padding(bottom = 12.dp))
                }
                if (unaddedRoles.isNotEmpty() && catalogReady && directory != null) {
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(end = 8.dp), modifier = Modifier.fillMaxWidth().padding(bottom = 14.dp)) {
                        itemsIndexed(unaddedRoles, key = { _, r -> r.id }, contentType = { _, _ -> "starter_role_card" }) { idx, role ->
                            val tint = ExpertBubbleColor.entries[idx % ExpertBubbleColor.entries.size]
                            val roleTitle = expertRoleText(role.name, language)
                            Surface(
                                shape = RoundedCornerShape(NolaRadius.panel), color = MaterialTheme.colorScheme.surface,
                                modifier = Modifier.width(224.dp).clickable(enabled = !busy) { beginCreate(role, tint) }.testTag("expert.starter.${role.id}"),
                            ) {
                                Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        Box(Modifier.size(28.dp).clip(RoundedCornerShape(NolaRadius.sm)).background(tint.background(darkAppearance))
                                            .border(0.5.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(NolaRadius.sm)), contentAlignment = Alignment.Center) {
                                            Text(roleTitle.firstOrNull()?.uppercaseChar()?.toString() ?: "R", style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold)
                                        }
                                        Text(roleTitle, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                        Icon(NolaIcons.Plus, null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(16.dp))
                                    }
                                    Text(expertRoleText(role.description, language), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                }
                            }
                        }
                    }
                }
                when {
                    directory != null && filteredAgents.isEmpty() && !busy && needle.isNotEmpty() && agents.isNotEmpty() ->
                        NolaEmptyState(NolaIcons.Search, stringResource(R.string.chat_no_matching_experts))
                    directory != null && filteredAgents.isEmpty() && !busy -> NolaEmptyState(
                        NolaConcepts.Experts, stringResource(R.string.expert_empty_title), stringResource(R.string.expert_empty_message),
                        action = if (catalogReady) ({
                            Button({ beginCreate() }, shape = NolaDialogTokens.buttonShape, colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(),
                                elevation = nolaFlatButtonElevation(), contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp), modifier = Modifier.heightIn(min = 48.dp)) {
                                Text(stringResource(R.string.room_create_agent))
                            }
                        }) else null,
                    )
                    else -> LazyColumn(
                        modifier = (if (isFullScreen) Modifier.weight(1f) else Modifier.heightIn(max = 420.dp)).fillMaxWidth().testTag("expert.directory.list"),
                    ) {
                        itemsIndexed(filteredAgents, key = { _, agent -> agent.id }, contentType = { _, _ -> "expert_row" }) { position, agent ->
                            val bubbleColor = rememberExpertBubbleColor(agent.id)
                            val roleId = agent.defaults["selectedPromptTemplateID"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.contentOrNull
                            val roleLabel = roleId?.let { id -> roles.firstOrNull { it.id == id }?.let { expertRoleText(it.name, language) } ?: templateCatalog?.templates?.firstOrNull { it.id == id }?.name }
                            Column(Modifier.nolaGroupItem(position == 0, position == filteredAgents.lastIndex).testTag("expert.row.${agent.id}").clickable(enabled = !busy && catalogReady) { editAgent(agent) }) {
                                if (position > 0) NolaGroupDivider(inset = 68.dp)
                                Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 10.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                    Box(Modifier.size(40.dp).clip(RoundedCornerShape(NolaRadius.md)).background(bubbleColor.background(darkAppearance))
                                        .border(0.75.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(NolaRadius.md)), contentAlignment = Alignment.Center) {
                                        Text(agent.shownName(language).trim().firstOrNull()?.uppercaseChar()?.toString() ?: "E", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                                    }
                                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                            Text(agent.shownName(language), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                            if (agent.availability == "archived") NolaBadge(stringResource(R.string.expert_archived), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                                        }
                                        if (!roleLabel.isNullOrBlank()) NolaBadge(roleLabel, tint = MaterialTheme.colorScheme.primary)
                                        if (agent.description.isNotBlank()) Text(agent.shownDescription(language), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                    }
                                    Box {
                                        IconButton({ actionsID = agent.id }, Modifier.sizeIn(minWidth = 44.dp, minHeight = 44.dp).testTag("expert.actions.${agent.id}"), enabled = !busy) {
                                            Icon(NolaIcons.More, stringResource(R.string.expert_actions, agent.shownName(language)))
                                        }
                                        DropdownMenu(actionsID == agent.id, { actionsID = null }) {
                                            DropdownMenuItem({ Text(stringResource(R.string.expert_color_action)) }, { actionsID = null; colorID = agent.id }, enabled = !busy)
                                            val archived = agent.availability == "archived"
                                            val conflictMsg = stringResource(R.string.expert_conflict_refresh)
                                            DropdownMenuItem(
                                                { Text(stringResource(if (archived) R.string.expert_restore else R.string.expert_archive)) },
                                                modifier = Modifier.testTag("expert.availability.${agent.id}"),
                                                enabled = !busy && agent.availability in setOf("active", "archived"),
                                                onClick = {
                                                    actionsID = null
                                                    perform {
                                                        val snap = directory ?: return@perform
                                                        val orig = snap.agents.firstOrNull { it.id == agent.id } ?: return@perform
                                                        check(orig.revision == agent.revision && orig.availability == agent.availability) { conflictMsg }
                                                        directory = dataSource.updateAgent(state.conversationId, editorScope?.storeEpoch,
                                                            orig.copy(availability = if (archived) "active" else "archived"), orig.name, orig.description, snap)
                                                        dataSource.refreshConversationExperts(false)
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
        }
        if (editing) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedButton({ back() }, Modifier.heightIn(min = 48.dp).testTag("expert.editor.cancel"), enabled = !busy, shape = RoundedCornerShape(NolaRadius.md)) {
                    Text(stringResource(R.string.common_cancel))
                }
                val saveEnabled = !busy && catalogReady && name.isNotBlank() && directory != null &&
                    (editorOwnerKey == null || editorOwnerKey == sourceKey) &&
                    (executor != null || effort == "automatic" || effort in declaredEfforts) &&
                    (!modelSelectionTouched || inheritModel || selectedModel != null) && (editingID != null || inheritModel || selectedModel != null)
                NolaActionButton(
                    enabled = saveEnabled, modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("expert.editor.save"),
                    onClick = {
                        perform {
                            val snap = directory ?: return@perform
                            check(editorOwnerKey == null || editorOwnerKey == sourceKey) { sourceChangedMessage }
                            val original = editingID?.let { id -> snap.agents.firstOrNull { it.id == id } }
                            check(!modelSelectionTouched || inheritModel || selectedModel != null) { selectedModelUnavailableMessage }
                            val desiredModel = if (inheritModel) null else selectedModel?.let(::conversationModelIdentity)
                            val changeModel = if (original == null) !inheritModel else modelSelectionTouched && desiredModel != originalModelSelection
                            val changeTemplate = templateSelectionTouched && templateID != originalTemplateSelection
                            if (changeTemplate && templateID != null) {
                                val currentRoles = dataSource.roleTemplates(state.conversationId, editorScope?.storeEpoch).templates
                                if (currentRoles.none { it.id == templateID }) {
                                    val cat = dataSource.readableExpertTemplates()
                                    check(cat.templates.any { it.id == templateID }) { selectedTemplateUnreadableMessage }
                                    templateCatalog = cat; templateCatalogFailed = false
                                }
                                roles = currentRoles
                            }
                            val merged = mergeExpertEditorDefaults(
                                original = original?.defaults ?: buildJsonObject {}, changeModel = changeModel,
                                selectedModel = desiredModel?.let { buildJsonObject { put("modelSelectionID", it) } },
                                changeTemplate = changeTemplate, selectedTemplateId = templateID,
                                reasoningEffort = effort.takeIf { executor == null },
                                changeExecutor = executor != (original?.defaults?.get("expertExecutor") as? JsonObject), executor = executor,
                                resetModelParameters = resetModelParameters?.takeIf { it == desiredModel },
                                changeSystemPrompt = original == null || systemPrompt != originalSystemPrompt, systemPrompt = systemPrompt,
                                changeAllowedTools = original == null || selectedTools != originalSelectedTools, allowedTools = selectedTools,
                                changeSubagentCallable = original == null || subagentCallable != originalSubagentCallable, subagentCallable = subagentCallable,
                            )
                            val defaults = if (editorScope?.remote != false) merged else JsonObject(merged + ("toolsetIds" to JsonArray(selectedSets.map(::JsonPrimitive))))
                            val agentID = original?.id ?: newAgentID ?: UUID.randomUUID().toString().also { newAgentID = it }
                            val attempted = PersistentAgent(agentID, name.trim(), original?.revision ?: 0L, original?.availability ?: "active", defaults, description.trim())
                            directory = try {
                                val next = if (original == null) dataSource.createAgent(state.conversationId, editorScope?.storeEpoch, attempted.name, defaults, snap, attempted.description, agentID)
                                else dataSource.updateAgent(state.conversationId, editorScope?.storeEpoch, original.copy(defaults = defaults), attempted.name, attempted.description, snap)
                                check(next.agents.any { confirmsExpertDefinition(it, attempted) }) { saveFailedMessage }
                                next
                            } catch (c: CancellationException) { throw c } catch (f: Exception) {
                                val recovered = try { dataSource.directory(state.conversationId, editorScope?.storeEpoch) } catch (c: CancellationException) { throw c } catch (_: Exception) { null }
                                if (recovered?.agents?.any { confirmsExpertDefinition(it, attempted) } != true) throw f
                                recovered
                            }
                            saveExpertBubbleColor(context, agentID, ExpertBubbleColor.fromKey(draftColorKey))
                            dataSource.refreshConversationExperts(false); editing = false; editingID = null
                        }
                    },
                ) { Text(stringResource(R.string.common_save)) }
            }
        }
    }
}

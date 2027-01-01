package com.nola.data.repository

import com.nola.core.AndroidAgentPermissionMode
import com.nola.core.NolaJson
import com.nola.core.int
import com.nola.core.obj
import com.nola.core.str
import com.nola.data.local.*
import com.nola.data.remote.api.*
import com.nola.data.remote.dto.BotConversationReceipt
import com.nola.data.remote.dto.BotSummaryDto
import com.nola.domain.model.*
import com.nola.domain.projection.*
import com.nola.llm.local.DeviceModelStore
import java.util.UUID
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*

internal fun hostSessionKey(localId: String) = "web_host_chat_session/$localId"

/** The two texts that a person keeps with a chat. */
data class ConversationNotes(val knowledgePoints: String = "", val wiki: String = "") {
    fun toJson() = buildJsonObject { put("keyPointsMarkdown", knowledgePoints); put("wikiMarkdown", wiki) }
}

/** What Core holds after a save. [refused]: an edited text had also changed elsewhere, and the edit was not saved. */
class SavedConversationNotes(val notes: ConversationNotes, val refused: Boolean = false, val configurationRevision: Long = 0)

interface ConversationRepository {
    suspend fun attachHostBot(
        hostId: String, binding: ExecutionHostBinding, receipt: BotConversationReceipt, parameters: ModelParameters,
    ): Conversation
    suspend fun createConversation(
        title: String? = null, language: String? = null, modelInfo: ModelInfo? = null,
        promptResponseStyle: String? = null, permissionMode: String? = null,
        parameters: ModelParameters? = null, hostBinding: ExecutionHostBinding? = null,
        id: String = UUID.randomUUID().toString(),
    ): Conversation
    suspend fun getConversation(id: String): Conversation?
    suspend fun getAllConversations(): List<Conversation>
    suspend fun getProjection(id: String): ConversationProjectionV1
    suspend fun getContextUsage(id: String): ConversationProjectionV1.ContextUsage = getProjection(id).contextUsage
    suspend fun getProjectionWindow(id: String, beforeOrdinal: Long?): ConversationProjectionWindowV1
    suspend fun prepareRemoteSubmission(
        sourceHostId: String, clientId: String, conversationId: String, conversationTitle: String,
        submissionId: String, userText: String, userMeta: Map<String, String>?, createdAtMs: Long,
        userMessageId: String = submissionId, queuedMessageId: String? = null,
    ): RemoteSubmissionIntent
    suspend fun bindRemoteSubmissionRequest(identity: RemoteSubmissionIdentity, request: JsonObject): RemoteSubmissionIntent
    suspend fun readRemoteSubmissionIntent(conversationId: String): RemoteSubmissionIntent?
    suspend fun acceptRemoteSubmissionReceipt(receipt: RemoteSubmissionReceipt): RemoteSubmissionIntent
    suspend fun abandonPreparedRemoteSubmission(identity: RemoteSubmissionIdentity): RemoteSubmissionIntent
    suspend fun adoptObservedRemoteRun(receipt: RemoteSubmissionReceipt)
    suspend fun getMessages(convId: String): List<ConversationMessage>
    suspend fun getActiveMessages(convId: String): List<ConversationMessage>
    suspend fun getArchivedMessages(convId: String): List<ConversationMessage>
    suspend fun deleteConversation(id: String)
    suspend fun updateTitle(id: String, title: String)
    suspend fun updateSessionMemory(id: String, memory: String)
    /** Save the notes of a chat that were edited from [base]. Core refuses an edit of a text that changed elsewhere since. */
    suspend fun updateNotes(id: String, notes: ConversationNotes, base: ConversationNotes): SavedConversationNotes
    suspend fun selectModel(id: String, model: ModelInfo, parameters: ModelParameters, expectedRevision: Long): Conversation
    suspend fun selectHost(id: String, binding: ExecutionHostBinding, parameters: ModelParameters, expectedRevision: Long): Conversation
    /** The model settings of a chat; [inherited] fills what the chat does not say. */
    suspend fun modelParameters(id: String, model: ModelInfo, inherited: ModelParameters): ModelParameters
    suspend fun saveModelParameters(id: String, model: ModelInfo, value: ModelParameters, expectedBaseline: ModelParameters?, expectedRevision: Long): Conversation
    suspend fun updateGenerationOverride(id: String, model: ModelInfo, value: ConversationGenerationOverride): Long
    suspend fun updateResponseStyle(id: String, style: String?): Long
    suspend fun updatePermissionMode(id: String, mode: String, expectedRevision: Long, owner: PermissionConfigurationOwner)
    suspend fun updateExecutionBackend(id: String, backend: String, sessions: Map<String, String>): Long
    suspend fun touchLastActive(id: String)
}

@Singleton
class ConversationRepositoryImpl @Inject constructor(
    private val applicationRuntime: AndroidApplicationRuntime,
    private val assistantJournal: AndroidAssistantJournal,
    private val deviceModelStore: DeviceModelStore,
) : ConversationRepository {
    private val json = NolaJson.Default
    private val sourceOverrides = CanonicalDataSourceOverrides { applicationRuntime.execute(it.jsonObject) }
    private suspend fun <T> io(block: suspend () -> T): T = withContext(Dispatchers.IO) { block() }
    private fun requireHeader(id: String): CanonicalConversation = applicationRuntime.loadConversationHeader(id) ?: error("Conversation is missing: $id")

    override suspend fun attachHostBot(
        hostId: String, binding: ExecutionHostBinding, receipt: BotConversationReceipt, parameters: ModelParameters,
    ): Conversation = io {
        val id = receipt.conversationId
        val bot = receipt.bot
        require(hostId.isNotBlank() && UUID.fromString(id).toString() == id)
        validateExecutionHostBinding(binding)
        val permission = bot.permissionProfile?.let(::requireValidConversationPermissionMode)
        val key = hostSessionKey(id)
        val previous = applicationRuntime.productSetting(key)?.let { json.parseToJsonElement(it.valueJson).jsonObject }
        if (previous != null) {
            check(previous.str("host") == hostId && previous.str("session") == id)
        }
        // A retry can arrive after the write committed but before the header was hydrated.
        if (applicationRuntime.loadConversationHeader(id) != null) {
            check(previous != null)
            return@io checkNotNull(getConversation(id)).also {
                check(it.botId == bot.id && it.executionHostBinding == binding)
            }
        }
        // Publish the session mapping before the header becomes visible to chat and history.
        if (previous == null) {
            val reference = buildJsonObject { put("host", hostId); put("session", id) }
            applicationRuntime.putProductSetting(key, reference.toString(), System.currentTimeMillis())
        }
        createConfiguredConversation(
            bot.name, null, ModelInfo("web-host", "Nola Web Host", ModelInfo.ModelSource.WebHost),
            null, permission, parameters, binding, id, bot,
        )
    }

    override suspend fun createConversation(
        title: String?, language: String?, modelInfo: ModelInfo?, promptResponseStyle: String?,
        permissionMode: String?, parameters: ModelParameters?, hostBinding: ExecutionHostBinding?, id: String,
    ): Conversation = io {
        createConfiguredConversation(title, language, modelInfo, promptResponseStyle, permissionMode, parameters, hostBinding, id)
    }

    private suspend fun createConfiguredConversation(
        title: String?, language: String?, modelInfo: ModelInfo?, promptResponseStyle: String?,
        permissionMode: String?, parameters: ModelParameters?, hostBinding: ExecutionHostBinding?, id: String,
        hostBot: BotSummaryDto? = null,
    ): Conversation {
        requireValidPromptResponseStyle(promptResponseStyle)
        permissionMode?.let(::requireValidConversationPermissionMode)
        val now = System.currentTimeMillis()
        val isHost = modelInfo?.source == ModelInfo.ModelSource.WebHost
        require(!isHost || hostBinding != null) { "Host connection binding is missing" }
        require(isHost || hostBinding == null)
        val identity = modelInfo?.takeUnless { isHost }?.let(::conversationModelIdentity)
        if (identity != null) requireNotNull(resolveModel(identity)) { "Selected model is unavailable" }
        val settings = AndroidConversationSettings(
            language = language, modelSelectionID = identity, executionHostBinding = hostBinding,
            promptResponseStyle = promptResponseStyle, permissionModeRawValue = permissionMode,
            botId = hostBot?.id, botName = hostBot?.name, botAvatarColor = hostBot?.avatarColor,
            botAvatarImage = hostBot?.avatarImage, botModelOverride = hostBot?.modelOverride,
        )
        val encoded = if (isHost) {
            JsonObject(json.parseToJsonElement(json.encodeToString(settings)).jsonObject + initialHostSettings(requireNotNull(hostBinding), requireNotNull(parameters))).toString()
        } else json.encodeToString(settings)
        val initial = json.parseToJsonElement(
            if (modelInfo != null && parameters != null && !isHost) writeConversationParameters(encoded, modelInfo, parameters) else encoded,
        ).jsonObject.toMutableMap()
        initial.remove("knowledgePoints"); initial.remove("wiki")
        initial["titleSource"] = JsonPrimitive(if (title.isNullOrBlank()) "automatic" else "user")
        initial["knowledge"] = buildJsonObject { put("keyPointsMarkdown", settings.knowledgePoints); put("wikiMarkdown", settings.wiki); put("updatedAt", JsonNull) }
        applicationRuntime.createConversation(id, title.orEmpty(), now, now, JsonObject(initial).toString())
        return requireNotNull(getConversation(id))
    }

    override suspend fun getConversation(id: String): Conversation? = io { applicationRuntime.loadConversationHeader(id)?.let { resolveHeader(it) } }

    private suspend fun resolveHeader(header: CanonicalConversation): Conversation {
        val settings = header.settings()
        val model = resolveModel(settings.modelSelectionID, settings.executionHostBinding)
        val selected = sourceOverrides.resolve(header.id)
            .filter { it.enabled }.map { "data_source:${it.sourceId}" }
        return header.toDomain(model, settings).copy(dataSourceIds = applicationRuntime.systemSources(header.id).allowed.toList() + selected)
    }

    override suspend fun getAllConversations(): List<Conversation> = io {
        val modelCache = HashMap<String, ModelInfo?>()
        var cachedLocal: List<ModelInfo>? = null
        applicationRuntime.listRootConversationHeaders().mapNotNull { header ->
            val resolved = if (header.configurationRevision != null) {
                header.copy(settingsJson = header.settingsJson ?: applicationRuntime.loadConversationSettingsJson(header.id))
            } else applicationRuntime.loadConversationHeader(header.id) ?: return@mapNotNull null
            val settings = resolved.settings(); val identity = settings.modelSelectionID
            val model = when {
                settings.executionHostBinding != null -> if (identity == null) ModelInfo("web-host", "Nola Web Host", ModelInfo.ModelSource.WebHost) else null
                identity == null -> null
                else -> modelCache.getOrPut(identity) {
                    val locals = if (identity.startsWith("local:")) {
                        cachedLocal ?: deviceModelStore.installedModels().map { ModelInfo(it.id, it.displayName, ModelInfo.ModelSource.Local) }.also { cachedLocal = it }
                    } else emptyList()
                    resolveConversationModel(identity, applicationRuntime::modelProfile, locals)
                }
            }
            resolved.toDomain(model, settings)
        }
    }

    private suspend fun resolveModel(identity: String?, binding: ExecutionHostBinding? = null): ModelInfo? {
        if (binding != null) return if (identity == null) ModelInfo("web-host", "Nola Web Host", ModelInfo.ModelSource.WebHost) else null
        val locals = if (identity?.startsWith("local:") == true) deviceModelStore.installedModels().map { ModelInfo(it.id, it.displayName, ModelInfo.ModelSource.Local) } else emptyList()
        return resolveConversationModel(identity, applicationRuntime::modelProfile, locals)
    }

    override suspend fun getProjection(id: String): ConversationProjectionV1 = io { applicationRuntime.loadConversationProjectionV1(id) }
    override suspend fun getContextUsage(id: String): ConversationProjectionV1.ContextUsage = io {
        ConversationProjectionV1Decoder.decodeContextUsage(applicationRuntime.execute(buildJsonObject { put("type", "load_conversation_context_usage_v1"); put("conversation_id", id) }).jsonObject)
    }
    override suspend fun getProjectionWindow(id: String, beforeOrdinal: Long?): ConversationProjectionWindowV1 = io {
        applicationRuntime.loadConversationProjectionWindowV1(id, beforeOrdinal, limit = 80, contentByteLimit = 512_000)
            .let { it.copy(projection = assistantJournal.overlay(it.projection, it.assistantJournalHeads)) }
    }
    override suspend fun prepareRemoteSubmission(
        sourceHostId: String, clientId: String, conversationId: String, conversationTitle: String,
        submissionId: String, userText: String, userMeta: Map<String, String>?, createdAtMs: Long, userMessageId: String,
        queuedMessageId: String?,
    ): RemoteSubmissionIntent = io {
        applicationRuntime.prepareRemoteSubmission(sourceHostId, clientId, conversationId, conversationTitle,
            submissionId, userText, userMeta?.let { json.encodeToString(it) }, createdAtMs, userMessageId, queuedMessageId)
    }
    override suspend fun bindRemoteSubmissionRequest(identity: RemoteSubmissionIdentity, request: JsonObject) = io { applicationRuntime.bindRemoteSubmissionRequest(identity, request) }
    override suspend fun readRemoteSubmissionIntent(conversationId: String) = io { applicationRuntime.readRemoteSubmissionIntent(conversationId) }
    override suspend fun acceptRemoteSubmissionReceipt(receipt: RemoteSubmissionReceipt) = io { applicationRuntime.acceptRemoteSubmissionReceipt(receipt) }
    override suspend fun abandonPreparedRemoteSubmission(identity: RemoteSubmissionIdentity) = io { applicationRuntime.abandonPreparedRemoteSubmission(identity) }
    override suspend fun adoptObservedRemoteRun(receipt: RemoteSubmissionReceipt) = io { applicationRuntime.adoptObservedRemoteRun(receipt) }
    override suspend fun getMessages(convId: String): List<ConversationMessage> = io { canonicalMessages(convId) }
    override suspend fun getActiveMessages(convId: String): List<ConversationMessage> = io { val a = archivedMessageIDs(convId); canonicalMessages(convId).filterNot { it.id in a } }
    override suspend fun getArchivedMessages(convId: String): List<ConversationMessage> = io { val a = archivedMessageIDs(convId); canonicalMessages(convId).filter { it.id in a } }
    override suspend fun deleteConversation(id: String) = io { applicationRuntime.deleteConversation(id) }
    override suspend fun updateTitle(id: String, title: String) = io { applicationRuntime.renameConversation(id, title, System.currentTimeMillis()) }
    override suspend fun updateSessionMemory(id: String, memory: String) = io { applicationRuntime.replaceContextSummary(applicationRuntime.prepareContextCompaction(id), memory) }
    override suspend fun updateNotes(id: String, notes: ConversationNotes, base: ConversationNotes) = io {
        val patch = buildJsonObject { put("knowledge", JsonObject(notes.toJson() + ("base" to base.toJson()))) }
        val refused = when (applicationRuntime.patchConversationConfiguration(id, null, patch.toString())) {
            is ConfigurationCommitResult.Committed -> false
            is ConfigurationCommitResult.Conflict -> true
            is ConfigurationCommitResult.NotFound -> error("Conversation is missing: $id")
        }
        val now = requireNotNull(getConversation(id)) { "Conversation is missing: $id" }
        SavedConversationNotes(ConversationNotes(now.knowledgePoints, now.wiki), refused, now.configurationRevision)
    }

    override suspend fun selectModel(id: String, model: ModelInfo, parameters: ModelParameters, expectedRevision: Long): Conversation = io {
        requireNotNull(resolveModel(conversationModelIdentity(model))) { "Selected model is unavailable" }
        val stored = requireHeader(id)
        if (stored.configurationRevision != expectedRevision) throw ConcurrentModificationException("Conversation changed while selecting model")
        applicationRuntime.selectConversationExecution(id, expectedRevision, conversationModelSelection(stored.settingsJson, model, parameters)).requireCommitted()
        requireNotNull(getConversation(id))
    }

    override suspend fun modelParameters(id: String, model: ModelInfo, inherited: ModelParameters): ModelParameters = io {
        val stored = requireHeader(id)
        if (model.source != ModelInfo.ModelSource.WebHost) readConversationParameters(stored.settingsJson, model, inherited)
        else readHostParameters(stored.settingsJson).takeIf { stored.settings().executionHostBinding != null } ?: inherited
    }

    override suspend fun selectHost(id: String, binding: ExecutionHostBinding, parameters: ModelParameters, expectedRevision: Long): Conversation = io {
        applicationRuntime.selectConversationExecution(id, expectedRevision, conversationHostSelection(binding, parameters)).requireCommitted()
        requireNotNull(getConversation(id))
    }

    override suspend fun saveModelParameters(id: String, model: ModelInfo, value: ModelParameters, expectedBaseline: ModelParameters?, expectedRevision: Long): Conversation = io {
        val stored = requireHeader(id)
        if (model.source == ModelInfo.ModelSource.WebHost) {
            if (stored.configurationRevision != expectedRevision || stored.settings().modelSelectionID != null ||
                (expectedBaseline != null && readHostParameters(stored.settingsJson) != expectedBaseline)
            ) throw ConcurrentModificationException("Host configuration changed while editing")
            selectHost(id, requireNotNull(stored.settings().executionHostBinding), value, expectedRevision)
        } else {
            if (stored.configurationRevision != expectedRevision || stored.settings().modelSelectionID.let { it != null && it != conversationModelIdentity(model) }) {
                throw ConcurrentModificationException("Conversation model changed while editing parameters")
            }
            val patch = changedConversationParameters(model, value, expectedBaseline)
            applicationRuntime.patchConversationConfiguration(id, expectedRevision, patch.toString()).requireCommitted()
            requireNotNull(getConversation(id))
        }
    }

    override suspend fun updateGenerationOverride(id: String, model: ModelInfo, value: ConversationGenerationOverride): Long = io {
        value.validate()
        val current = requireHeader(id)
        applicationRuntime.patchConversationConfiguration(id, requireNotNull(current.configurationRevision), conversationGenerationPatch(ConversationGenerationOverride.modelKey(model), value).toString()).requireCommitted()
        requireNotNull(applicationRuntime.loadConversationHeader(id)?.configurationRevision) { "Canonical conversation configuration revision is missing" }
    }

    override suspend fun updateResponseStyle(id: String, style: String?): Long = io {
        requireValidPromptResponseStyle(style); updateSettings(id) { copy(promptResponseStyle = style) }
    }

    override suspend fun updatePermissionMode(id: String, mode: String, expectedRevision: Long, owner: PermissionConfigurationOwner) = io {
        requireValidConversationPermissionMode(mode)
        val runId = when (owner) {
            PermissionConfigurationOwner.Inactive -> null
            is PermissionConfigurationOwner.Local -> owner.key.runId
            is PermissionConfigurationOwner.Remote -> owner.identity.submissionId
        }
        applicationRuntime.setConversationPermission(id, expectedRevision, runId, (owner as? PermissionConfigurationOwner.Remote)?.identity?.sourceHostId, mode).requireCommitted()
        Unit
    }

    override suspend fun updateExecutionBackend(id: String, backend: String, sessions: Map<String, String>): Long = io {
        updateSettings(id) { copy(executionBackend = backend, externalExecutionSessions = sessions) }
    }
    override suspend fun touchLastActive(id: String) = io { updateSettings(id) { this }; Unit }

    private fun updateSettings(id: String, transform: AndroidConversationSettings.() -> AndroidConversationSettings): Long {
        val stored = requireHeader(id)
        val before = stored.settingsJson?.let { json.parseToJsonElement(it).jsonObject } ?: JsonObject(emptyMap())
        val after = json.parseToJsonElement(transformConversationSettings(stored.settingsJson, transform)).jsonObject
        val changes = (before.keys + after.keys).filter { before[it] != after[it] }.associateWith { after[it] ?: JsonNull }.toMutableMap()
        if (changes.containsKey("knowledgePoints") || changes.containsKey("wiki")) {
            changes.remove("knowledgePoints"); changes.remove("wiki")
            changes["knowledge"] = buildJsonObject {
                put("keyPointsMarkdown", after["knowledgePoints"] ?: JsonPrimitive("")); put("wikiMarkdown", after["wiki"] ?: JsonPrimitive(""))
            }
        }
        changes.remove("version")
        changes.remove("permissionModeRawValue")?.let { changes["permissionProfile"] = it }
        val rev = requireNotNull(stored.configurationRevision)
        if (changes.isEmpty()) return rev
        applicationRuntime.patchConversationConfiguration(id, rev, JsonObject(changes).toString()).requireCommitted()
        return requireNotNull(applicationRuntime.loadConversationHeader(id)?.configurationRevision) { "Canonical conversation configuration revision is missing" }
    }

    private fun canonicalMessages(id: String): List<ConversationMessage> {
        val window = applicationRuntime.loadConversationProjectionWindowV1(id)
        check(!window.hasMore)
        return CanonicalConversationProjector.project(assistantJournal.overlay(window.projection, window.assistantJournalHeads))
    }

    private fun archivedMessageIDs(id: String): Set<String> =
        applicationRuntime.loadConversationHeader(id)?.settings()?.compactedMemoryEntries.orEmpty().flatMap(CompactedMemoryEntry::archivedMessageIds).toSet()
}

@Serializable
internal data class AndroidConversationSettings(
    val version: Int = 1, val language: String? = null, val sessionMemory: String = "",
    val knowledgePoints: String = "", val wiki: String = "",
    @Serializable(with = CanonicalTimestampSerializer::class) val lastCompactedAt: Long? = null,
    @SerialName("selectedPromptTemplateID") val selectedPromptTemplateId: String? = null,
    val dataSourceIds: List<String> = emptyList(), val modelSelectionID: String? = null,
    val agentRoomOwner: AgentRoomContextOwner? = null, val executionHostBinding: ExecutionHostBinding? = null,
    val promptResponseStyle: String? = null, val permissionModeRawValue: String? = null,
    val executionBackend: String = "nola", val externalExecutionSessions: Map<String, String> = emptyMap(),
    val persistenceEnabled: Boolean = true, val compactedMemoryEntries: List<CompactedMemoryEntry> = emptyList(),
    val botId: String? = null, val botName: String? = null, val botAvatarColor: String? = null, val botAvatarImage: String? = null,
    val botModelOverride: String? = null, val botReasoningEffort: String? = null, val botEnabled: Boolean? = null,
)

internal fun requireValidConversationPermissionMode(value: String): String = AndroidAgentPermissionMode.fromWireValue(value).wireValue

internal fun transformConversationSettings(stored: String?, transform: AndroidConversationSettings.() -> AndroidConversationSettings): String {
    val json = NolaJson.Default
    val original = stored?.let { json.parseToJsonElement(it).jsonObject } ?: JsonObject(emptyMap())
    val current = json.decodeFromString<AndroidConversationSettings>(original.toString())
    val before = json.parseToJsonElement(json.encodeToString(current)).jsonObject
    val updated = current.transform()
    if (updated.promptResponseStyle != current.promptResponseStyle) requireValidPromptResponseStyle(updated.promptResponseStyle)
    if (updated.permissionModeRawValue != current.permissionModeRawValue) updated.permissionModeRawValue?.let(::requireValidConversationPermissionMode)
    val after = json.parseToJsonElement(json.encodeToString(updated)).jsonObject
    val merged = original.toMutableMap()
    (before.keys + after.keys).forEach { k -> if (before[k] != after[k]) after[k]?.let { merged[k] = it } ?: merged.remove(k) }
    return JsonObject(merged).toString()
}

internal fun conversationGenerationPatch(modelKey: String, value: ConversationGenerationOverride): JsonObject {
    require(modelKey.isNotBlank()); value.validate()
    val fields = buildJsonObject { value.maxContextLength?.let { put("maxContextLength", it) }; value.maxOutputTokens?.let { put("maxOutputTokens", it) } }
    return JsonObject(mapOf("modelOverrides" to JsonObject(mapOf(modelKey to fields))))
}

internal fun readConversationGenerationOverrides(stored: String?): Map<String, ConversationGenerationOverride> {
    val models = runCatching { stored?.let { NolaJson.Default.parseToJsonElement(it).jsonObject.obj("modelOverrides") } }.getOrNull() ?: return emptyMap()
    return models.mapNotNull { (k, el) ->
        val f = el as? JsonObject ?: return@mapNotNull null
        val v = ConversationGenerationOverride(f.int("maxContextLength"), f.int("maxOutputTokens"))
        if (runCatching { v.validate() }.isFailure) null else k to v
    }.toMap()
}

internal fun decodeConversationSettings(settingsJson: String?): AndroidConversationSettings {
    val decoder = NolaJson.Default
    val base = settingsJson?.let { runCatching { decoder.decodeFromString<AndroidConversationSettings>(it) }.getOrNull() } ?: AndroidConversationSettings()
    val fields = settingsJson?.let { runCatching { decoder.parseToJsonElement(it).jsonObject }.getOrNull() } ?: return base
    val knowledge = fields.obj("knowledge")
    return base.copy(
        agentRoomOwner = fields["agentRoomOwner"]?.takeUnless { it is JsonNull }
            ?.let { runCatching { decoder.decodeFromJsonElement(AgentRoomContextOwner.serializer(), it) }.getOrNull() } ?: base.agentRoomOwner,
        knowledgePoints = knowledge?.str("keyPointsMarkdown") ?: base.knowledgePoints,
        wiki = knowledge?.str("wikiMarkdown") ?: base.wiki,
        selectedPromptTemplateId = fields.str("selectedPromptTemplateID") ?: base.selectedPromptTemplateId,
        permissionModeRawValue = fields.str("permissionModeRawValue") ?: fields.str("permissionProfile") ?: fields.str("permission_profile") ?: base.permissionModeRawValue,
        botId = fields.str("botId")?.takeIf { it.isNotBlank() } ?: fields.str("bot_id")?.takeIf { it.isNotBlank() },
        botName = fields.str("botName")?.takeIf { it.isNotBlank() } ?: fields.str("bot_name")?.takeIf { it.isNotBlank() },
        botAvatarColor = fields.str("botAvatarColor")?.takeIf { it.isNotBlank() } ?: fields.str("bot_avatar_color")?.takeIf { it.isNotBlank() },
        botAvatarImage = fields.str("botAvatarImage")?.takeIf { it.isNotBlank() } ?: fields.str("bot_avatar_image")?.takeIf { it.isNotBlank() },
        botModelOverride = fields.str("botModelOverride")?.takeIf { it.isNotBlank() } ?: fields.str("model_override")?.takeIf { it.isNotBlank() },
        botReasoningEffort = fields.str("botReasoningEffort")?.takeIf { it.isNotBlank() } ?: fields.str("bot_reasoning_effort")?.takeIf { it.isNotBlank() },
        botEnabled = (fields["botEnabled"] as? JsonPrimitive)?.booleanOrNull ?: (fields["bot_enabled"] as? JsonPrimitive)?.booleanOrNull ?: base.botEnabled,
    )
}

private fun CanonicalConversation.settings(): AndroidConversationSettings = decodeConversationSettings(settingsJson)

private fun CanonicalConversation.toDomain(model: ModelInfo?, s: AndroidConversationSettings): Conversation = Conversation(
    id = id, title = title.ifEmpty { null }, shelf = shelf, createdAt = createdAtMs, lastActiveAt = updatedAtMs,
    language = s.language, sessionMemory = s.sessionMemory, knowledgePoints = s.knowledgePoints, wiki = s.wiki,
    lastCompactedAt = s.lastCompactedAt, selectedPromptTemplateId = s.selectedPromptTemplateId, dataSourceIds = s.dataSourceIds,
    modelSelectionID = s.modelSelectionID, agentRoomOwner = s.agentRoomOwner,
    configurationRevision = requireNotNull(configurationRevision) { "Canonical conversation configuration revision is missing" },
    executionHostBinding = s.executionHostBinding, selectedModelInfo = model, generationOverrides = readConversationGenerationOverrides(settingsJson),
    promptResponseStyle = s.promptResponseStyle, permissionMode = s.permissionModeRawValue, executionBackend = s.executionBackend,
    workspaceRoot = workspaceRoot, lastUserMessageAt = lastUserMessageAtMs, externalExecutionSessions = s.externalExecutionSessions,
    persistenceEnabled = s.persistenceEnabled, compactedMemoryEntries = s.compactedMemoryEntries,
    botId = s.botId, botName = s.botName, botAvatarColor = s.botAvatarColor, botAvatarImage = s.botAvatarImage,
    botModelOverride = s.botModelOverride, botReasoningEffort = s.botReasoningEffort, botEnabled = s.botEnabled,
)

package com.nola.ui.screen.chat

import com.nola.core.NolaJson
import com.nola.core.AndroidAgentPermissionMode
import com.nola.data.remote.dto.VerifyNodes
import com.nola.data.remote.dto.HostConversationProject
import com.nola.data.remote.dto.WorkerTask
import com.nola.data.remote.dto.WorkerTarget
import com.nola.data.remote.dto.WorkerInvitation
import com.nola.data.remote.dto.WorkerAccess
import com.nola.data.remote.dto.VerifyRun
import com.nola.data.remote.dto.VerifyRunSummary
import com.nola.data.remote.dto.VerifyDecision
import com.nola.data.remote.api.WebHostApiService.QueueAction
import com.nola.data.remote.api.NolaTailcatTransport
import com.nola.ui.components.BuiltinToolNames
import com.nola.data.local.readableExpertTemplates
import com.nola.data.local.*
import com.nola.data.local.requireIdentity
import com.nola.data.local.loadPreparedEditedResend
import com.nola.data.local.loadRunIdentity
import com.nola.data.local.prepareInPlaceResend
import com.nola.data.local.inPlace
import com.nola.data.local.AndroidPreparedEditedResend
import com.nola.data.local.AndroidPrepareEditedResend
import com.nola.data.local.remoteUiEpoch
import com.nola.data.local.previewUiSurface
import com.nola.data.local.readUiSurfaceRevision
import com.nola.data.local.readUiSurfaceChanges
import com.nola.data.local.submitUiInteraction

import com.nola.agent.context.ChatContextPreparationRequest
import com.nola.agent.context.ChatContextPreparer
import android.content.Context
import com.nola.util.DiagnosticLog as Log
import android.net.Uri
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.data.remote.api.RemoteRunObservation
import com.nola.data.remote.api.RemoteSubmissionIdentity
import com.nola.data.remote.api.RemoteSubmissionIntent
import com.nola.data.local.ConversationPhase
import com.nola.data.remote.api.RemoteSubmissionPhase
import com.nola.data.remote.api.remoteSubmissionReconciliationRequest
import com.nola.data.remote.api.preparePairedSubmission
import com.nola.data.remote.api.decodeRemoteSubmissionReceipt
import com.nola.llm.provider.LocalLlamaProvider
import com.nola.llm.provider.LocalModelRuntimeState
import com.nola.agent.trace.AgentTraceEvent
import com.nola.agent.trace.AgentTraceProjection
import com.nola.agent.trace.AgentTraceSession
import com.nola.core.AgentCoreMessage
import com.nola.core.AgentCoreRuntimeConfig
import com.nola.core.AndroidAgentExecutionMode
import com.nola.core.DeviceAgentCoordinatorEvent
import com.nola.core.AgentCoreTaskProjection
import com.nola.core.decodeAgentCoreTaskProjection
import com.nola.core.AgentCoreAndroidToolPlan
import com.nola.core.AndroidContextRoute
import com.nola.core.AndroidPreparedContext
import com.nola.core.AndroidAgentPermissionAction
import com.nola.core.AndroidAgentPermissionDecision
import com.nola.core.AndroidAgentPermissionRequest
import com.nola.core.AndroidAgentTurnRequest
import com.nola.core.AndroidAgentTurnService
import com.nola.core.modelReferences
import com.nola.core.modelFacingTools
import com.nola.core.AndroidCanonicalTurnDescriptor
import com.nola.core.IntelligenceEvent
import com.nola.core.IntelligenceIngestRequest
import com.nola.core.IntelligenceTaskOutcome
import com.nola.core.PersonalIntelligenceCore
import com.nola.data.health.AndroidHealthAvailability
import com.nola.data.health.AndroidHealthDataSource
import com.nola.data.local.datastore.ModelParametersStore
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.local.datastore.reportedNameFor
import com.nola.data.repository.ChatRepository
import com.nola.data.repository.AgentTraceRepository
import com.nola.data.repository.ContextRepository
import com.nola.data.repository.ConversationRepository
import com.nola.data.repository.AndroidConversationSettings
import com.nola.data.repository.hostSessionKey
import com.nola.data.repository.ModelRepository
import com.nola.data.remote.sse.SseEvent
import com.nola.data.remote.dto.HOST_PERMISSION_PROTOCOL_VERSION
import com.nola.domain.model.ChatRole
import com.nola.domain.model.Conversation
import com.nola.domain.model.ConversationShelf
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.domain.model.DataSourceCatalogBuilder
import com.nola.domain.model.HostAgentPermissionRequest
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.model.decodeAgentThinkingFromMeta
import com.nola.domain.model.decodeHostToolEventsFromMeta
import com.nola.domain.model.encodeAgentTraceProjectionForMeta
import com.nola.domain.model.encodeHostToolEventsForMeta
import com.nola.domain.projection.CONVERSATION_SURFACE_LIVE_META_KEY
import com.nola.domain.projection.CanonicalConversationProjector
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.projection.CompactionSourceNavigator
import com.nola.domain.model.HostComputerUseHost
import com.nola.domain.model.HostComputerUseStatus
import com.nola.domain.model.HostNativeBrowserHost
import com.nola.domain.model.HostNativeBrowserStatus
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.McpServerConfig
import com.nola.domain.model.MemorySearchHit
import com.nola.domain.model.ModelInput
import com.nola.domain.model.ModelParameters
import com.nola.domain.model.ProcessingState
import com.nola.domain.model.ReplyProgress
import com.nola.domain.model.UploadedContent
import com.nola.domain.model.UnifiedDataSource
import com.nola.domain.model.ANDROID_HEALTH_DATA_SOURCE_ID
import com.nola.domain.model.UnifiedDataSourceConnectionState
import com.nola.llm.ModelService
import com.nola.llm.provider.WebAgentProvider
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.catch
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.async
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import com.nola.data.local.conversationSourceOwner
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.long
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.util.TimeZone
import java.util.UUID
import javax.inject.Inject

private class UnconfirmedPermission(val requested: AndroidAgentPermissionMode, message: String) : IllegalStateException(message)

internal fun conversationPermissionMode(
    stored: String?,
    default: com.nola.core.AndroidAgentPermissionMode,
): com.nola.core.AndroidAgentPermissionMode =
    if (stored == null) default else com.nola.core.AndroidAgentPermissionMode.fromWireValue(stored)

private val CHAT_ATTACHMENT_BLOCK = Regex(
    pattern = """<attachment\b[^>]*>.*?</attachment>""",
    options = setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
)

private fun List<JsonObject>.dropLastUserMessage(): List<JsonObject> {
    val lastUserIndex = indexOfLast { message ->
        message["role"]?.jsonPrimitive?.contentOrNull == "user"
    }
    if (lastUserIndex < 0) return this
    return filterIndexed { index, _ -> index != lastUserIndex }
}

private fun agentCoreMessage(message: JsonObject): AgentCoreMessage? {
    val role = message["role"]?.jsonPrimitive?.contentOrNull ?: return null
    val content = message["content"]?.jsonPrimitive?.contentOrNull.orEmpty()
    val toolCalls = message["tool_calls"]?.jsonArray?.mapNotNull { it as? JsonObject }.orEmpty()
    if (content.isBlank() && toolCalls.isEmpty()) return null
    return AgentCoreMessage(
        role = role,
        content = content,
        name = message["name"]?.jsonPrimitive?.contentOrNull,
        toolCallId = message["tool_call_id"]?.jsonPrimitive?.contentOrNull,
        toolCalls = toolCalls,
    )
}

@HiltViewModel
class ChatViewModel @Inject constructor(
    private val conversationRepo: ConversationRepository,
    private val contextRepo: ContextRepository,
    private val chatRepo: ChatRepository,
    private val memoryProfileDataStore: com.nola.data.local.datastore.MemoryProfileDataStore,
    private val modelRepo: ModelRepository,
    private val modelService: ModelService,
    private val deviceModelStore: com.nola.llm.local.DeviceModelStore,
    private val localLlamaProvider: LocalLlamaProvider,
    private val webAgentProvider: WebAgentProvider,
    private val tailcatTransport: NolaTailcatTransport,
    private val assistantJournal: com.nola.data.local.AndroidAssistantJournal,
    private val prefs: PreferenceDataStore,
    private val modelParamsStore: ModelParametersStore,
    private val agentTraceRepository: AgentTraceRepository,
    private val healthDataSource: AndroidHealthDataSource,
    private val agentTurnService: AndroidAgentTurnService,
    private val contextPreparer: ChatContextPreparer,
    private val roomCoordinator: com.nola.data.repository.RoomCoordinator,
    private val applicationRuntime: com.nola.data.local.AndroidApplicationRuntime,
    @ApplicationContext private val context: Context
) : ViewModel() {
    private val defaultModel = com.nola.data.local.AppDefaultModel(prefs, applicationRuntime)

    internal data class HostConversationTarget(
        val owner: String?,
        val remoteId: String?,
        val binding: com.nola.domain.model.ExecutionHostBinding?,
        val hostId: String,
    ) {
        constructor(state: ChatUiState) : this(state.conversationId, state.v2SessionId, state.executionHostBinding, state.pairedHostIdentity)
    }

    private suspend fun selectedConversationHost(target: HostConversationTarget): WebAgentProvider.Config {
        val state = _uiState.value
        check(HostConversationTarget(state) == target && state.currentModel?.source == ModelInfo.ModelSource.WebHost)
        val config = if (target.owner.isNullOrBlank()) {
            checkNotNull(webAgentProvider.config)
        } else {
            resolveBoundHost(checkNotNull(target.binding))
        }
        require(target.hostId.isNotBlank() && target.hostId == config.expectedHostId && config.token.isNotBlank())
        return config
    }

    private suspend fun hostConversationId(target: HostConversationTarget): String {
        val localId = checkNotNull(target.owner).also { require(it.isNotBlank()) }
        return target.remoteId?.takeIf(String::isNotBlank) ?: readHostSession(target.hostId, localId) ?: localId
    }

    private suspend fun <T> withConversationHost(
        target: HostConversationTarget, block: suspend (WebAgentProvider.Config) -> T,
    ): T = withContext(Dispatchers.IO) {
        val host = selectedConversationHost(target)
        check(HostConversationTarget(_uiState.value) == target)
        block(host).also { check(HostConversationTarget(_uiState.value) == target) }
    }

    internal suspend fun workerAccess(target: HostConversationTarget): List<WorkerAccess> =
        withConversationHost(target) { webAgentProvider.workerAccess(it) }

    internal suspend fun issueWorkerCode(target: HostConversationTarget, device: WorkerTarget): WorkerInvitation =
        withConversationHost(target) { webAgentProvider.issueWorkerCode(it, device) }

    internal suspend fun revokeWorker(target: HostConversationTarget, record: WorkerAccess) =
        withConversationHost(target) { webAgentProvider.revokeWorker(it, record) }

    internal suspend fun verifyNodes(target: HostConversationTarget): VerifyNodes =
        withConversationHost(target) { webAgentProvider.verifyNodes(it) }

    internal suspend fun verifyRuns(target: HostConversationTarget): List<VerifyRunSummary> =
        withConversationHost(target) { webAgentProvider.verifyRuns(it, hostConversationId(target)) }

    internal suspend fun conversationProject(target: HostConversationTarget): HostConversationProject =
        withConversationHost(target) { webAgentProvider.conversationProject(it, hostConversationId(target)) }

    internal suspend fun dispatchWorkerTask(target: HostConversationTarget, task: WorkerTask): VerifyRunSummary =
        withConversationHost(target) { webAgentProvider.dispatchWorkerTask(it, hostConversationId(target), task) }

    internal suspend fun cancelVerifyRun(target: HostConversationTarget, run: VerifyRun) =
        withConversationHost(target) { webAgentProvider.cancelVerifyRun(it, hostConversationId(target), run) }

    internal suspend fun verifyDecision(target: HostConversationTarget, run: VerifyRun, decision: VerifyDecision) = withContext(Dispatchers.IO) {
        val config = selectedConversationHost(target)
        val owner = hostConversationId(target)
        check(HostConversationTarget(_uiState.value) == target && run.belongsTo(owner))
        webAgentProvider.verifyDecision(config, owner, run, decision)
    }

    /** Commands, context and queued messages belong to the conversation's saved host. */
    private data class CommandHost(val id: String, val config: WebAgentProvider.Config)

    // A saved computer is independent of the API/local model on the current draft.
    internal val computerPairing = prefs.computerPairing
    internal val activeGrantHostId = prefs.webHostIdentity
    internal val continuity = ChatContinuity(
        viewModelScope, webAgentProvider.webHostApi, applicationRuntime,
        roster = {
            val active = prefs.activeWebHostProfileId()
            prefs.listSavedWebHosts().filter { it.identity.isNotBlank() }.sortedByDescending { it.id == active }.map {
                ComputerSource(it.id, it.identity, it.computerName, it.address, it.pin, it.alias)
            }
        },
        rememberName = { source, name ->
            prefs.updateWebHostMetadata(source.profileId, observedIdentity = source.hostId, reportedName = name)
        },
        savedHost = { id -> prefs.savedWebHostConfiguration(id)?.let { buildHostConfig(it) } },
        route = { local ->
            withContext(Dispatchers.IO) {
                val host = commandHost(local, null)
                if (host == null) ConversationTarget(local) else ConversationTarget(host.id, host.config)
            }
        },
        bookmarkHostId = { id ->
            hostSessionReference(id)?.takeIf { it["handoff"] == JsonPrimitive(true) }?.let { bookmark ->
                requireNotNull(bookmark["host"]?.jsonPrimitive?.contentOrNull?.takeIf(String::isNotBlank))
            }
        },
        ownSessions = { host ->
            withContext(Dispatchers.IO) {
                conversationRepo.getAllConversations().filter { it.executionHostBinding != null }.mapNotNullTo(mutableSetOf()) { row ->
                    hostSessionReference(row.id)?.takeIf { it["host"] == JsonPrimitive(host) && it["handoff"] != JsonPrimitive(true) }
                        ?.get("session")?.jsonPrimitive?.contentOrNull
                }
            }
        },
        open = ::openComputerConversation,
        relinquish = { id ->
            composerDrafts.flushPendingDebounces()
            runRegistry.find(composerDrafts.ownerKey(id))?.let { session ->
                session.queuedHere.clear()
                session.steerRequest?.cancel()
                session.successorCancellationRequested = true
                session.directHistoryJob?.cancel()
            }
        },
    )

    private suspend fun openComputerConversation(
        host: WebAgentProvider.Config, row: com.nola.data.remote.api.ComputerConversation, storeEpoch: String?,
    ): String = conversationCreationMutex.withLock {
        val binding = com.nola.domain.model.ExecutionHostBinding(host.hostBaseUrl, host.pinnedCertificateSha256.ifBlank { null })
        // Each bookmark owns its drafts. Re-pairing through a different endpoint
        // or opening a replacement Store must never import another owner's draft.
        val key = JsonArray(listOf("handoff", host.expectedHostId, storeEpoch.orEmpty(), row.id,
            host.hostBaseUrl, host.pinnedCertificateSha256).map(::JsonPrimitive)).toString()
        val local = UUID.nameUUIDFromBytes(key.toByteArray(Charsets.UTF_8)).toString()
        val current = conversationRepo.getConversation(local)
        if (current != null) {
            val saved = hostSessionReference(local)
            require(current.executionHostBinding == binding && saved?.get("handoff") == JsonPrimitive(true))
            require(readHostSession(host.expectedHostId, local) == row.id)
        } else {
            // Older v2 bookmarks did not include the endpoint and epoch in the ID.
            // Only Core's published source evidence can prove their original owner.
            if (storeEpoch != null) {
                val legacyKey = "handoff\u0000" + host.expectedHostId + "\u0000" + row.id
                val legacy = UUID.nameUUIDFromBytes(legacyKey.toByteArray(Charsets.UTF_8)).toString()
                val reference = hostSessionReference(legacy)
                if (reference != null && reference["handoff"] == JsonPrimitive(true) &&
                    reference["host"] == JsonPrimitive(host.expectedHostId) && reference["session"] == JsonPrimitive(row.id) &&
                    conversationRepo.getConversation(legacy)?.executionHostBinding == binding &&
                    withContext(Dispatchers.IO) { applicationRuntime.conversationSourceOwner(legacy) } ==
                        com.nola.data.local.ConversationSourceOwner.Remote(host.expectedHostId, storeEpoch)
                ) return@withLock legacy
            }
            withContext(kotlinx.coroutines.NonCancellable + Dispatchers.IO) {
                // Record the source first so even an interrupted create cannot leave an
                // apparently ordinary local chat pointing at another device.
                rememberHostSession(host.expectedHostId, local, row.id, handoff = true)
                conversationRepo.createConversation(
                    id = local, title = row.title,
                    modelInfo = ModelInfo("web-host", context.getString(R.string.models_web_host), ModelInfo.ModelSource.WebHost),
                    parameters = ModelParameters(), hostBinding = binding,
                )
            }
        }
        local
    }

    private suspend fun commandHost(id: String, sessionId: String?): CommandHost? {
        // Routing only needs the persisted binding and source owner. Hydrating the
        // entire conversation also discovers models and data sources on every tap.
        val header = requireNotNull(applicationRuntime.loadConversationHeader(id))
        val settings = header.settingsJson?.let {
            com.nola.core.NolaJson.Default.decodeFromString(AndroidConversationSettings.serializer(), it)
        } ?: AndroidConversationSettings()
        val source = applicationRuntime.conversationSourceOwner(id)
        val binding = settings.executionHostBinding
        if (binding == null) {
            require(source == com.nola.data.local.ConversationSourceOwner.Local)
            return null
        }
        require(settings.modelSelectionID == null && source != com.nola.data.local.ConversationSourceOwner.Unavailable)
        val config = resolveBoundHost(binding)
        if (source is com.nola.data.local.ConversationSourceOwner.Remote) require(source.hostId == config.expectedHostId)
        return CommandHost(sessionId?.takeIf(String::isNotBlank) ?: readHostSession(config.expectedHostId, id) ?: id, config)
    }

    internal suspend fun botContext(id: String): BotContextSnapshot? = withContext(Dispatchers.IO) {
        val host = commandHost(id, _uiState.value.takeIf { it.conversationId == id }?.v2SessionId)
        val result = if (host != null) {
            webAgentProvider.botContext(host.id, host.config)
        } else {
            applicationRuntime.execute(buildJsonObject {
                put("type", "bot_context_get")
                put("conversation_id", id)
            }).jsonObject
        }
        val snapshot = result.getValue("context")
        if (snapshot == JsonNull) null else Json { ignoreUnknownKeys = true }.decodeFromJsonElement<BotContextSnapshot>(snapshot)
    }

    private fun Throwable.isStaleQueueItem() = when (this) {
        is AndroidApplicationRuntime.RejectedMutation -> code == "queued_message_stale"
        is com.nola.data.remote.api.WebHostStatusException -> errorCode == "queued_message_stale"
        else -> false
    }

    // Queue failures must never offer to edit or resend a previous, successful turn.
    fun dismissQueueError(expected: ChatUiState) {
        val id = expected.conversationId ?: return
        fun clear(state: ChatUiState): ChatUiState =
            if (state.conversationId != id || state.queueErrorRes != expected.queueErrorRes) state
            else state.copy(queueErrorRes = null)
        updateChat(::clear)
    }

    private suspend fun mutateQueue(
        id: String, action: QueueAction, value: String, expectedRunId: String? = null,
    ): ConversationQueueResponse? {
        val session = runRegistry.find(composerDrafts.ownerKey(id))
        val owner = session?.state ?: _uiState
        val window = conversationLoads.currentGeneration()
        val response = owner.value.activeResponseId
        val lock = session?.queueMutations ?: kotlinx.coroutines.sync.Mutex()
        val traceQueue = android.util.Log.isLoggable("ConversationQueue", android.util.Log.DEBUG)
        if (traceQueue) android.util.Log.d("ConversationQueue", "Requested $action")
        return lock.withLock {
            if (session?.retired == true || owner.value.conversationId != id) return null
            if (expectedRunId != null && expectedRunId != owner.value.queueTargetRunId) {
                session?.queuedHere?.clear()
                owner.update { it.copy(queueErrorRes = R.string.chat_queue_stale) }
                return null
            }
            if (action != QueueAction.Remove && owner.value.permissionBlocksSubmission) return null
            try {
                val result = withContext(Dispatchers.IO) {
                    val host = commandHost(id, owner.value.v2SessionId)
                    if (traceQueue) android.util.Log.d("ConversationQueue", "Dispatch $action remote=" + (host != null))
                    if (host != null) {
                        continuity.ensureWritable(id)
                        // The computer goes on with the queue while this app is closed. Only a
                        // message that may use the tools of this phone has to wait for the phone.
                        val lendsTools = prefs.hostDeviceGrants.first().let {
                            it.enabled && it.identity.isNotBlank() && it.identity == host.config.expectedHostId
                        }
                        val sender = owner.value.currentExecutionBackend.takeIf { session?.directHostHistory == true && !lendsTools }
                        webAgentProvider.mutateQueue(host.id, action, value, host.config, expectedRunId, hostSendsWith = sender)
                    } else {
                        when (action) {
                            QueueAction.Enqueue -> applicationRuntime.enqueueConversationMessage(id, value)
                            QueueAction.EnqueueNow -> applicationRuntime.enqueueConversationMessage(id, value, "steer", expectedRunId)
                            QueueAction.Steer -> applicationRuntime.steerQueuedMessageNow(id, value, expectedRunId)
                            QueueAction.Remove -> applicationRuntime.removeQueuedMessage(id, value)
                        }
                    }
                }
                // The composer retires a draft only after an exact queue receipt.
                // Removal remains idempotent when a newer Core consumed the item at admission.
                if (action != QueueAction.Remove) {
                    val item = requireNotNull(result.item)
                    require(result.queuedMessages.singleOrNull { it.id == item.id } == item)
                    if (action == QueueAction.Steer) require(item.id == value)
                    else require(item.content == value.trim())
                    if (action != QueueAction.Enqueue) require(result.queuedMessages.firstOrNull() == item)
                }
                if (traceQueue) android.util.Log.d("ConversationQueue", "Receipt $action count=" + result.queuedMessages.size)
                owner.update {
                    if (it.conversationId == id) it.copy(queuedMessages = result.queuedMessages, queueErrorRes = null) else it
                }
                if (!conversationLoads.isCurrent(window) || session?.retired == true) return null
                if (session != null) {
                    if (session.queueWindow != window) session.queuedHere.clear()
                    session.queueWindow = window
                    session.queuedHere.retainAll(result.queuedMessages.map { it.id }.toSet())
                    if (result.item?.hostSend == true) followHostQueue(session, id)
                    else if (action == QueueAction.Enqueue && response != null && response == owner.value.activeResponseId &&
                        owner.value.processingState.isGenerating && !session.successorCancellationRequested) {
                        result.item?.let { session.queuedHere.add(it.id) }
                    }
                }
                result
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                val stale = failure.isStaleQueueItem()
                session?.queuedHere?.clear()
                Log.w("ConversationQueue", "Queue $action failed (" + failure.javaClass.simpleName + ")")
                val message = if (stale) R.string.chat_queue_stale else R.string.chat_queue_error
                owner.update { if (it.conversationId == id) it.copy(queueErrorRes = message) else it }
                if (stale && session != null) refreshQueue(session, id)
                null
            }
        }
    }

    suspend fun enqueueQueuedMessage(id: String, text: String) = mutateQueue(id, QueueAction.Enqueue, text)
    suspend fun enqueueMessageNow(id: String, text: String, expectedRunId: String) =
        mutateQueue(id, QueueAction.EnqueueNow, text, expectedRunId)
    suspend fun steerQueuedMessageNow(id: String, item: String, expectedRunId: String) =
        mutateQueue(id, QueueAction.Steer, item, expectedRunId)
    suspend fun removeQueuedMessage(id: String, item: String) = mutateQueue(id, QueueAction.Remove, item)

    private suspend fun refreshQueue(session: ChatRunSession, id: String) {
        val before = session.state.value
        val queue = runCancellable {
            withContext(Dispatchers.IO) {
                val host = commandHost(id, before.v2SessionId)
                if (host == null) applicationRuntime.conversationRuntimeSnapshot(id).queuedMessages
                else webAgentProvider.getConversationRuntimeSnapshot(host.id, host.config).queuedMessages
            }
        }.getOrNull() ?: return
        session.state.update {
            if (it.conversationId == id && it.queuedMessages == before.queuedMessages) it.copy(queuedMessages = queue) else it
        }
    }

    private suspend fun restoreRejectedQueue(session: ChatRunSession, id: String) {
        if (session.retired || session.state.value.conversationId != id || session.draftRetired) return
        session.queuedHere.clear()
        session.state.update { current ->
            session.preparationBase.copy(
                configurationRevision = current.configurationRevision, permissionMode = current.permissionMode,
                v2SessionId = current.v2SessionId, queuedMessages = current.queuedMessages,
                queueErrorRes = R.string.chat_queue_stale,
            )
        }
        refreshQueue(session, id)
    }

    private fun sendQueuedMessage(
        session: ChatRunSession, id: String, itemId: String, continueBatch: Boolean = false,
    ): Boolean {
        if (session.retired || session.runtime.hasOutstandingGeneration() || session.stopRequest?.isActive == true ||
            runRegistry.find(composerDrafts.ownerKey(id)) !== session) return false
        val state = displayedState.value
        if (state.conversationId != id || state.processingState.blocksInput || state.taskChildOwner != null ||
            preparingExpertPicker.value || state.permissionBlocksSubmission) return false
        val item = session.state.value.queuedMessages.firstOrNull()?.takeIf { it.id == itemId } ?: return false
        if (state.queuedMessages.firstOrNull() != item || session.queueWindow != conversationLoads.currentGeneration()) return false
        if (continueBatch && session.queuedHere.firstOrNull() != itemId) return false
        return dispatchSendMessage(item.content, submissionIdentity = UUID.randomUUID().toString(),
            expectedConversationId = id, queuedMessageId = item.id,
            queuedContinuation = if (continueBatch) session.queuedHere.drop(1) else emptyList())
    }

    /** The computer sends the next message. This page goes over to its reply, unless a reply still runs. */
    private fun followHostQueue(session: ChatRunSession, id: String) {
        val configuration = session.configuration ?: return
        if (session.state.value.conversationId == id) runRegistry.enter(session) {
            observeDirectHostHistory(id, configuration, afterReply = true)
        }
    }

    // A loading screen, a failed stream and a stopped turn can all become idle.
    // Only a verified successful completion can advance ordinary queued text.
    private fun advanceQueuedAfterSuccess(session: ChatRunSession) {
        val state = session.state.value
        val id = state.conversationId ?: return
        val item = state.queuedMessages.firstOrNull()?.takeIf { !it.hostSend } ?: return
        if (!session.dispatchStarted || session.successorCancellationRequested || session.queuedMessageId != null ||
            session.steerRequest?.isActive == true || item.mode != "queue" ||
            state.processingState != ProcessingState.Idle || !state.error.isNullOrBlank() || state.queueErrorRes != null) return
        viewModelScope.launch(Dispatchers.Main) {
            if (!session.successorCancellationRequested && session.steerRequest?.isActive != true) {
                sendQueuedMessage(session, id, item.id, continueBatch = true)
            }
        }
    }

    /** Only the item explicitly chosen by the user can follow an interrupted turn. */
    fun sendSteeredMessage(id: String, responseId: String?, result: ConversationQueueResponse) {
        val target = result.item?.takeIf { !it.hostSend }?.id ?: return
        val session = runRegistry.find(composerDrafts.ownerKey(id)) ?: return
        val state = session.state.value
        if (state.conversationId != id || displayedState.value.conversationId != id ||
            state.queuedMessages.firstOrNull()?.id != target || state.processingState == ProcessingState.AwaitingRecovery ||
            responseId != null && session.successorCancellationRequested ||
            state.processingState.isGenerating && state.activeResponseId != responseId) return
        session.steerRequest?.cancel()
        // A Core cancellation must also wake an Android-side approval waiter.
        if (state.processingState.isGenerating && (!result.cancelledActiveRun || session.runtime.agentTurnHandle() != null)) {
            cancelGeneration(session.ownerKey, responseId)
        }
        session.steerRequest = viewModelScope.launch(Dispatchers.Main) {
            session.stopRequest?.join()
            session.runtime.awaitGenerationEnd()
            if (state.processingState.isGenerating && session.state.value.processingState != ProcessingState.Idle) return@launch
            sendQueuedMessage(session, id, target)
        }
    }

    suspend fun executeSlashCommand(
        conversationId: String?,
        input: String,
        locale: String,
    ): Result<com.nola.data.local.AndroidApplicationRuntime.CoreSlashCommandResult> = withContext(Dispatchers.IO) {
        runCancellable {
            val initial = _uiState.value
            check(initial.conversationId == conversationId)
            val target = HostConversationTarget(initial)
            val host = conversationId?.let { commandHost(it, initial.v2SessionId) }
            val config = host?.config ?: if (conversationId == null && initial.currentModel?.source == ModelInfo.ModelSource.WebHost) {
                selectedConversationHost(target)
            } else null
            check(HostConversationTarget(_uiState.value) == target)
            if (config != null && conversationId != null) continuity.ensureWritable(conversationId)
            if (config != null) webAgentProvider.executeSlashCommand(host?.id, input, locale, config)
            else applicationRuntime.executeSlashCommand(conversationId, input, locale)
        }
    }

    private inline fun <T> runCancellable(block: () -> T): Result<T> = try {
        Result.success(block())
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        Result.failure(error)
    }

    private inline fun launchCancellable(
        scope: CoroutineScope = viewModelScope,
        crossinline onError: (Exception) -> Unit = { e -> updateChat { it.copy(error = e.localizedMessage ?: e.javaClass.simpleName) } },
        crossinline block: suspend CoroutineScope.() -> Unit,
    ): Job = scope.launch {
        try {
            block()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            onError(error)
        }
    }

    private inline fun updateConversationState(
        convId: String?,
        crossinline transform: (ChatUiState) -> ChatUiState,
    ) {
        updateChat { if (it.conversationId == convId) transform(it) else it }
    }

    private fun ChatUiState.withClearedInteractiveQueues(
        processingState: ProcessingState = this.processingState,
        error: String? = this.error,
        thinkingFinished: Boolean = this.thinkingFinished,
        terminalToolStatus: String? = null,
    ): ChatUiState = copy(
        processingState = processingState,
        error = error,
        thinkingFinished = thinkingFinished,
        hostPermissionQueue = emptyList(),
        userQuestionQueue = emptyList(),
        submittingUserQuestionId = null,
        agentPermissionRequest = null,
        agentPermissionAction = null,
        toolEvents = terminalToolStatus?.let { finalizeRunningToolEvents(toolEvents, it) } ?: toolEvents,
    )

    private fun ChatUiState.resetTurnToIdle(
        thinkingFinished: Boolean = false,
        clearHostPermissions: Boolean = false,
        clearAnswerSources: Boolean = false,
    ): ChatUiState = copy(
        processingState = ProcessingState.Idle,
        currentResponse = "",
        replyProgress = null,
        activeResponseId = null,
        activeTurnId = null,
        activeResponseStartedAt = null,
        thinking = "",
        thinkingFinished = thinkingFinished,
        toolEvents = emptyList(),
        hostPermissionQueue = if (clearHostPermissions) emptyList() else hostPermissionQueue,
        answerSources = if (clearAnswerSources) emptyList() else answerSources,
    )

    private fun dropRetiredMessages(owner: String, priorMessages: List<ConversationMessage>, prefixSize: Int, ignoreCase: Boolean = false) {
        val retired = priorMessages.drop(prefixSize).mapTo(mutableSetOf()) { it.id }
        updateChat { current ->
            val matches = if (ignoreCase) current.conversationId.equals(owner, ignoreCase = true) else current.conversationId == owner
            if (!matches) current else current.copy(messages = current.messages.filterNot { it.id in retired })
        }
    }

    private suspend fun buildHostConfig(
        host: PreferenceDataStore.WebHostConfiguration,
        timezone: String? = null,
        maxIterations: Int? = null,
    ): WebAgentProvider.Config = WebAgentProvider.Config(
        hostBaseUrl = host.address,
        token = host.token,
        timezone = timezone ?: TimeZone.getDefault().id,
        maxIterations = maxIterations ?: 0,
        expectedHostId = host.identity,
        clientId = prefs.getOrCreateClientUuid(),
        pinnedCertificateSha256 = host.pin,
    )

    private fun joinAndResolveExpertParticipants(
        initialRoom: com.nola.data.repository.AgentRoomSnapshot,
        selectedAgentIds: Set<String>,
        revisions: Map<String, Long>,
        members: Map<String, com.nola.data.repository.RoomParticipant>,
        directoryProvider: () -> com.nola.data.repository.AgentDirectory,
        joinRoom: (com.nola.data.repository.PersistentAgent, com.nola.data.repository.AgentRoomSnapshot) -> com.nola.data.repository.AgentRoomSnapshot,
    ): Pair<com.nola.data.repository.AgentRoomSnapshot, List<AndroidExpertParticipantReference>> {
        var room = initialRoom
        var cachedDirectory: com.nola.data.repository.AgentDirectory? = null
        val sortedIds = selectedAgentIds.sorted()
        for (id in sortedIds) {
            if (selectedExpertParticipant(room, id, revisions[id], members[id]) == null) {
                val directory = cachedDirectory ?: directoryProvider().also { cachedDirectory = it }
                val candidate = directory.agents.singleOrNull { it.id == id && it.availability == "active" }
                    ?: throw ExpertSelectionChanged()
                room = joinRoom(checkedExpertCandidate(directory, id, revisions[id] ?: candidate.revision), room)
            }
        }
        val participants = sortedIds.map { id ->
            val member = room.room.participants.singleOrNull { it.agentId == id && it.active }
                ?: throw ExpertSelectionChanged()
            AndroidExpertParticipantReference(member.id, member.agentId, member.agentRevision, member.contextConversationId)
        }
        return room to participants
    }

    private val uiIntents = com.nola.data.local.UiInteractionIntentStore(java.io.File(context.noBackupFilesDir, "ui-submission-intents.json"))
    internal suspend fun restoreUiInteraction(identity: com.nola.data.local.UiSurfaceIdentity): com.nola.data.local.UiSubmission? =
        withContext(Dispatchers.IO) { uiIntents.pending(identity) }

    private suspend fun <T> dispatchUiSurface(
        conversationId: String,
        remote: suspend (WebAgentProvider.Config) -> T,
        local: () -> T,
    ): T = withContext(Dispatchers.IO) {
        val conversation = checkNotNull(conversationRepo.getConversation(conversationId))
        val binding = conversation.executionHostBinding
        if (binding != null) remote(resolveBoundHost(binding))
        else {
            check(conversation.selectedModelInfo?.source != ModelInfo.ModelSource.WebHost) { "Remote conversation has no bound Host" }
            local()
        }
    }

    internal suspend fun loadUiSurfaceChanges(identity: com.nola.data.local.UiSurfaceIdentity, baseline: com.nola.data.local.UiSnapshot?): com.nola.data.local.UiSnapshot? =
        com.nola.data.local.applyUiSurfaceUpdate(
            identity,
            baseline,
            dispatchUiSurface(
                identity.owner.conversation_id,
                remote = { webAgentProvider.readUiSurfaceChanges(identity, baseline?.revision, it) },
                local = { applicationRuntime.readUiSurfaceChanges(identity, baseline?.revision) },
            ),
        )

    internal suspend fun loadUiSurfaceRevision(reference: com.nola.data.local.UiSurfaceRevisionRef): com.nola.data.local.UiSnapshot? =
        dispatchUiSurface(
            reference.identity.owner.conversation_id,
            remote = { webAgentProvider.readUiSurfaceRevision(reference, it) },
            local = { applicationRuntime.readUiSurfaceRevision(reference.identity, reference.revision) },
        )

    internal suspend fun previewUiSurface(input: com.nola.data.local.UiPreviewInput): com.nola.data.local.UiPreview =
        dispatchUiSurface(
            input.identity.owner.conversation_id,
            remote = { webAgentProvider.previewUiSurface(input, it) },
            local = { applicationRuntime.previewUiSurface(input) },
        )

    internal suspend fun submitUiInteraction(input: com.nola.data.local.UiSubmission): com.nola.ui.generative.UiSubmissionOutcome =
        withContext(Dispatchers.IO) {
            try {
                val conversationId = input.interaction.identity.owner.conversation_id
                val conversation = checkNotNull(conversationRepo.getConversation(conversationId)) {
                    context.getString(R.string.chat_conversation_unavailable)
                }
                val binding = conversation.executionHostBinding
                if (binding != null) {
                    val configuration = resolveBoundHost(binding)
                    val intent = uiIntents.stage(input, buildJsonObject {
                        put("host_id", configuration.expectedHostId); put("base_url", configuration.hostBaseUrl)
                        put("certificate", configuration.pinnedCertificateSha256)
                    })
                    val result = webAgentProvider.submitUiInteraction(input, configuration)
                    if (result.status != "unknown") uiIntents.retire(intent)
                    if (result.status == "committed" && result.receipt?.queued_submission_id != null) {
                        viewModelScope.launch(Dispatchers.Main.immediate) {
                            remoteUiWakeSuppressed.remove(conversationId)
                            wakeRemoteUiQueue(conversationId)
                        }
                    }
                    return@withContext when (result.status) {
                        "committed" -> com.nola.ui.generative.UiSubmissionOutcome.Committed(checkNotNull(result.receipt))
                        "rejected", "conflict" -> com.nola.ui.generative.UiSubmissionOutcome.Rejected(
                            result.message ?: context.getString(R.string.chat_ui_host_submission_rejected))
                        else -> com.nola.ui.generative.UiSubmissionOutcome.Unknown(
                            result.message ?: context.getString(R.string.chat_ui_host_submission_unknown))
                    }
                }
                check(conversation.selectedModelInfo?.source != ModelInfo.ModelSource.WebHost) {
                    "Remote conversation has no bound Host"
                }
                val intent = uiIntents.stage(input, buildJsonObject { put("local", true) })
                val receipt = try { applicationRuntime.submitUiInteraction(input) }
                catch (rejected: com.nola.data.local.AndroidApplicationRuntime.RejectedMutation) {
                    uiIntents.retire(intent); throw rejected
                }
                uiIntents.retire(intent)
                receipt.queued_submission_id?.let { commandId ->
                    viewModelScope.launch(Dispatchers.Main.immediate) {
                        dispatchQueuedUiInput(receipt.snapshot.identity.owner.conversation_id, commandId)
                    }
                }
                com.nola.ui.generative.UiSubmissionOutcome.Committed(receipt)
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (rejected: com.nola.data.local.AndroidApplicationRuntime.RejectedMutation) {
                com.nola.ui.generative.UiSubmissionOutcome.Rejected(
                    rejected.message ?: context.getString(R.string.chat_ui_submission_rejected))
            } catch (error: Exception) {
                com.nola.ui.generative.UiSubmissionOutcome.Unknown(
                    error.message ?: context.getString(R.string.chat_ui_submission_unknown))
            }
        }

    private val displayedState = MutableStateFlow(ChatUiState())
    internal val conversationOpening get() = conversationLoads.opening
    internal val conversationAgentDirectory = MutableStateFlow<com.nola.data.repository.AgentDirectory?>(null)
    internal val selectedConversationAgentIds = MutableStateFlow<Set<String>>(emptySet())
    private val selectedConversationAgentRevisions = mutableMapOf<String, Long>()
    private val selectedConversationAgentParticipants = androidx.compose.runtime.mutableStateMapOf<String, com.nola.data.repository.RoomParticipant>()
    private data class ExpertPickerSource(val host: String, val epoch: String)
    private var expertPickerSource: ExpertPickerSource? = null
    private suspend fun expertSelectionRepository(id: String?, refreshEmpty: Boolean = false): com.nola.data.repository.AgentRoomRepository {
        val pin = expertPickerSource
        val frozen = pin?.takeIf { selectedConversationAgentIds.value.isNotEmpty() || !refreshEmpty }
        val repository = expertRoomRepository(id, frozen?.epoch)
        require(frozen == null || repository.remoteHostId == frozen.host) { "Expert source changed; reopen the expert picker" }
        return repository
    }
    private fun mainExpertDirectory(repository: com.nola.data.repository.AgentRoomRepository, inline: Boolean = false): com.nola.data.repository.AgentDirectory {
        if (repository.remoteHostId != null) {
            val supported = try { repository.roleTemplates().features.let { it.mainAgentDelegation && (!inline || it.inlineExpertMentions) } }
            catch (failure: Exception) {
                if (failure is kotlinx.coroutines.CancellationException || failure is com.nola.data.remote.api.WebHostStatusException && failure.errorCode == "room_source_epoch_changed") throw failure
                throw IllegalStateException(context.getString(R.string.expert_role_catalog_unavailable), failure)
            }
            check(supported) { context.getString(if (inline) R.string.expert_mention_upgrade_host else R.string.expert_role_catalog_unavailable) }
        }
        return repository.directory()
    }
    private fun captureExpertPickerSource(repository: com.nola.data.repository.AgentRoomRepository) {
        val source = repository.remoteHostId?.let { ExpertPickerSource(it, checkNotNull(repository.observedSourceEpoch)) }
        require(selectedConversationAgentIds.value.isEmpty() || expertPickerSource == null || expertPickerSource == source) { "The selected expert source changed" }
        expertPickerSource = source
    }
    private val expertSelectionMutex = kotlinx.coroutines.sync.Mutex()
    internal data class ExpertRejoinRequest(val conversationId: String, val room: com.nola.data.repository.AgentRoomSnapshot,
        val agent: com.nola.data.repository.PersistentAgent)
    internal val expertRejoinRequest = MutableStateFlow<ExpertRejoinRequest?>(null)
    internal val expertRejoining = MutableStateFlow(false)
    internal val expertRejoinError = MutableStateFlow<String?>(null)
    internal val resumableExpertMessages = MutableStateFlow<Set<String>>(emptySet())
    internal val resumingExpertMessage = MutableStateFlow<String?>(null)
    internal data class ExpertParentMessageKey(val conversationId: String, val messageId: String)
    internal val conversationExpertReplies = MutableStateFlow<Map<ExpertParentMessageKey, List<ConversationExpertReply>>>(emptyMap())
    private val launchedAgentPermissionTracker = LaunchedAgentPermissionTracker()

    internal fun beginLaunchedAgentPermission(action: AndroidAgentPermissionAction): Boolean =
        launchedAgentPermissionTracker.beginLaunch(action)

    internal fun <T : AndroidAgentPermissionAction> consumeLaunchedAgentPermission(clazz: Class<T>): T? =
        launchedAgentPermissionTracker.consume(clazz)

    internal fun clearLaunchedAgentPermission(requestId: String) {
        launchedAgentPermissionTracker.clearIf(requestId)
    }

    internal data class ConversationExpertReply(
        val participant: com.nola.data.repository.RoomParticipant,
        val submissionId: String,
        val state: String,
        val text: String = "",
        val hostPermission: HostAgentPermissionRequest? = null,
        val localPermission: AndroidAgentPermissionRequest? = null,
        val message: ConversationMessage? = null,
        val thinking: String = "",
        val thinkingFinished: Boolean = true,
        val isStreaming: Boolean = false,
        val toolEvents: List<com.nola.domain.model.HostAgentToolEvent> = emptyList(),
        val permissionAction: AndroidAgentPermissionAction? = null,
    )

    private var expertDirectoryRefreshGeneration = 0L
    internal fun refreshConversationExperts(restoreSelection: Boolean = false) {
        val conversationId = _uiState.value.conversationId
        val generation = ++expertDirectoryRefreshGeneration
        viewModelScope.launch {
            val repository = runCatching { expertSelectionRepository(conversationId, true) }.getOrNull()
            val directory = runCatching { withContext(Dispatchers.IO) { repository?.let { mainExpertDirectory(it) } } }.getOrNull()
            if (generation != expertDirectoryRefreshGeneration) return@launch
            if (repository != null && directory != null) captureExpertPickerSource(repository)
            conversationAgentDirectory.value = directory
            if (restoreSelection && conversationId != null) {
                val association = runCatching { withContext(Dispatchers.IO) { expertRoomRepository(conversationId).forConversation(conversationId) } }.getOrNull()
                if (generation == expertDirectoryRefreshGeneration && association != null && _uiState.value.conversationId == conversationId) {
                    val active = association.room.room.participants.filter { it.active }.map { it.agentId }.toSet()
                    association.room.room.participants.filter { it.active }.forEach { member ->
                        selectedConversationAgentRevisions.putIfAbsent(member.agentId, member.agentRevision)
                        selectedConversationAgentParticipants.putIfAbsent(member.agentId, member)
                    }
                    selectedConversationAgentIds.value = selectedConversationAgentIds.value + active
                }
            }
        }
    }

    internal fun inlineMentionCandidate(agentId: String): InlineExpertMention? {
        val agent = conversationAgentDirectory.value?.agents?.singleOrNull { it.id == agentId && it.availability == "active" } ?: return null
        val member = pickerMembers.value[agentId]
        return InlineExpertMention(0, "@" + (member?.displayName ?: agent.name), agentId, member?.agentRevision ?: agent.revision,
            member, expertPickerSource?.host, expertPickerSource?.epoch)
    }

    internal val pickerMembers = MutableStateFlow<Map<String, com.nola.data.repository.RoomParticipant>>(emptyMap())

    internal fun requestLatestExpert(agentId: String) {
        val agent = conversationAgentDirectory.value?.agents?.singleOrNull { it.id == agentId && it.availability == "active" } ?: return
        val owner = displayedState.value.conversationId ?: return
        val generation = conversationLoads.currentGeneration()
        launchCancellable(onError = { failure ->
            if (generation == conversationLoads.currentGeneration())
                composerDrafts.forConversation(owner).notice.value = failure.localizedMessage
        }) {
            val room = withContext(Dispatchers.IO) { expertSelectionRepository(owner).forConversation(owner)?.room } ?: return@launchCancellable
            if (generation != conversationLoads.currentGeneration() || displayedState.value.conversationId != owner) return@launchCancellable
            val member = room.room.participants.singleOrNull { it.agentId == agentId && it.active } ?: return@launchCancellable
            if (member.agentRevision == agent.revision) return@launchCancellable
            expertRejoinRequest.value = ExpertRejoinRequest(owner, room, agent)
            expertRejoinError.value = null
        }
    }

    internal fun cancelExpertRejoin() {
        if (expertRejoining.value) return
        expertRejoinRequest.value = null; expertRejoinError.value = null
    }

    internal fun refreshExpertRejoin() {
        val request = expertRejoinRequest.value ?: return
        if (expertRejoining.value || displayedState.value.conversationId != request.conversationId) return
        expertRejoining.value = true; expertRejoinError.value = null
        val generation = conversationLoads.currentGeneration()
        viewModelScope.launch {
            try {
                val (directory, room) = withContext(Dispatchers.IO) { val repository = expertSelectionRepository(request.conversationId); mainExpertDirectory(repository) to repository.load(request.room.room.id) }
                if (displayedState.value.conversationId != request.conversationId || conversationLoads.currentGeneration() != generation || expertRejoinRequest.value != request) return@launch
                conversationAgentDirectory.value = directory
                val agent = directory.agents.singleOrNull { it.id == request.agent.id && it.availability == "active" }
                val member = room?.room?.participants?.singleOrNull { it.agentId == request.agent.id && it.active }
                if (agent == null || room == null || member?.agentRevision == agent.revision) {
                    expertRejoinRequest.value = null
                    composerDrafts.forConversation(request.conversationId).notice.value = context.getString(R.string.expert_profile_changed)
                } else expertRejoinRequest.value = ExpertRejoinRequest(request.conversationId, room, agent)
            } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
            catch (failure: Exception) {
                if (expertRejoinRequest.value == request) expertRejoinError.value = failure.localizedMessage
            } finally { expertRejoining.value = false }
        }
    }

    internal fun confirmExpertRejoin() {
        val request = expertRejoinRequest.value ?: return
        if (expertRejoining.value || displayedState.value.conversationId != request.conversationId) return
        val generation = conversationLoads.currentGeneration()
        fun current() = displayedState.value.conversationId == request.conversationId &&
            conversationLoads.currentGeneration() == generation && expertRejoinRequest.value == request
        expertRejoining.value = true; expertRejoinError.value = null
        viewModelScope.launch {
            expertSelectionMutex.withLock {
                try {
                    if (!current()) return@withLock
                    val joined = withContext(Dispatchers.IO) {
                        val agentRooms = expertSelectionRepository(request.conversationId)
                        try { agentRooms.roleTemplates() }
                        catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                        catch (_: Exception) { throw IllegalStateException(context.getString(R.string.expert_role_catalog_unavailable)) }
                        try { agentRooms.rejoin(request.agent, request.room) }
                        catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                        catch (failure: Exception) {
                            val observed = try { agentRooms.load(request.room.room.id) }
                            catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                            catch (_: Exception) { null }
                            if (observed == null) throw failure
                            try { rejoinedExpertParticipant(request.room, observed, request.agent) }
                            catch (_: Exception) { throw failure }
                            observed
                        }
                    }
                    if (!current()) return@withLock
                    val joinedMember = rejoinedExpertParticipant(request.room, joined, request.agent)
                    pickerMembers.update { it + (request.agent.id to joinedMember) }
                    // Explicitly swap all occurrences of this one expert in the owning unsent draft.
                    val draft = composerDrafts.forConversation(request.conversationId)
                    val current = draft.text.value
                    var edit = MentionEdit(androidx.compose.ui.text.input.TextFieldValue(current), draft.mentions)
                    for (previous in draft.mentions.asReversed().filter { it.agentId == request.agent.id }) {
                        val replacement = previous.copy(label = "@${joinedMember.displayName}", revision = joinedMember.agentRevision, member = joinedMember)
                        edit = insertExpert(edit.value, edit.mentions, androidx.compose.ui.text.TextRange(previous.start, previous.end), replacement)
                    }
                    draft.setContent(edit.value.text, edit.mentions)
                    expertRejoinRequest.value = null
                } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                catch (failure: Exception) {
                    if (current()) expertRejoinError.value = failure.localizedMessage ?: context.getString(R.string.expert_profile_changed)
                } finally { expertRejoining.value = false }
            }
        }
    }

    private val pendingExpertAdmissionByDraft = CanonicalUserMessageAdmissionRetryState()
    private val activeExpertAdmissionDrafts = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()

    private suspend fun dispatchExpertManifest(manifest: AndroidExpertMessageManifest) {
        val room = withContext(Dispatchers.IO) { checkNotNull(agentRooms.load(manifest.input.roomId)) }
        check(manifest.entries.size == manifest.input.selectedParticipants.size &&
            manifest.entries.map { it.participant } == manifest.input.selectedParticipants)
        val selected = manifest.entries.map { entry ->
            val receipt = withContext(Dispatchers.IO) { checkNotNull(agentRooms.submission(manifest.input.roomId, entry.childSubmissionId)) }
            check(receipt.contextConversationId == entry.participant.contextConversationId &&
                receipt.selectedParticipantId == entry.participant.participantId &&
                receipt.input.parentMessageId == manifest.input.userMessageId && receipt.input.text == manifest.input.text)
            receipt
        }
        roomSubmissions[room.room.id] = mergeRoomSubmissions(room.room.id, roomSubmissions[room.room.id].orEmpty(), selected)
        for (receipt in selected) {
            val owner = room.room.participants.single { it.id == receipt.selectedParticipantId }
            publishConversationExpertReply(manifest.input.userMessageId, owner, receipt, "")
            if (receipt.state in setOf("selected", "executing")) {
                viewModelScope.launch { dispatchRoomSubmission(room, receipt) }
            }
        }
    }

    /** A private native intent has its own family. Never send its request ID
     * through ordinary Application receipt recovery or clear a newer draft. */
    fun checkOriginalExpertHostRequest() {
        val state = _uiState.value
        val owner = state.conversationId ?: return
        if (state.checkingExpertHostAdmission) return
        val pending = state.pendingExpertHostAdmission ?: run { loadConversation(owner); return }
        val generation = conversationLoads.currentGeneration()
        fun current() = _uiState.value.conversationId == owner && conversationLoads.isCurrent(generation)
        _uiState.update { it.copy(checkingExpertHostAdmission = true, error = null) }
        viewModelScope.launch {
            var confirmed = false
            try {
                val manifest = withContext(Dispatchers.IO) { applicationRuntime.expertHostFactory.checkAdmission(pending) }
                check(manifest.input == pending.input && manifest.input.conversationId == owner)
                confirmed = true
                dispatchExpertManifest(manifest)
                val draftOwner = composerDrafts.ownerKey(owner)
                pendingExpertAdmissionByDraft.find(draftOwner, owner)?.let { pendingExpertAdmissionByDraft.confirm(draftOwner, it) }
                // No old submission ticket is acknowledged here: the composer
                // may contain input written after the interrupted invocation.
                if (current()) {
                    _uiState.update { it.copy(pendingExpertHostAdmission = null, expertHostConfirmationStatus = null,
                        checkingExpertHostAdmission = false) }
                    loadConversation(owner, background = false, reconcileNativeIntent = true)
                }
            } catch (cancel: kotlinx.coroutines.CancellationException) { throw cancel }
            catch (pendingOutcome: AndroidApplicationRuntime.ExpertHostPending) {
                if (current()) _uiState.update { it.copy(checkingExpertHostAdmission = false,
                    pendingExpertHostAdmission = pending.copy(requestId = pendingOutcome.requestId),
                    expertHostConfirmationStatus = context.getString(if (pendingOutcome.reopenRequired)
                        R.string.expert_host_reopen_confirmation else R.string.expert_host_awaiting_confirmation), error = null) }
            } catch (failure: Exception) {
                if (current()) _uiState.update {
                    if (!confirmed && failure is AndroidApplicationRuntime.ExpertHostRejected)
                        it.copy(pendingExpertHostAdmission = null, expertHostConfirmationStatus = null,
                            checkingExpertHostAdmission = false, processingState = ProcessingState.Error, error = failure.message)
                    else it.copy(checkingExpertHostAdmission = false, expertHostConfirmationStatus =
                        context.getString(R.string.expert_host_awaiting_confirmation), error = null)
                }
            }
        }
    }

    private suspend fun admitAndFanOutExpertOnly(
        text: String,
        messageMeta: Map<String, String>?,
        submittedState: ChatUiState,
        selectedAgentIds: Set<String>,
        draftOwner: String,
    ) {
        require(text.isNotBlank() && selectedAgentIds.isNotEmpty())
        require(messageMeta.isNullOrEmpty()) { "Expert-only messages currently support plain text only" }
        val selectedRevisions = selectedConversationAgentRevisions.toMap()
        val selectedMembers = selectedConversationAgentParticipants.toMap()
        val capture = composerDrafts.captureSubmission(draftOwner)
        val draftTicket = composerDrafts.prepareSubmission(capture)
        val previousAdmission = pendingExpertAdmissionByDraft.find(draftOwner, submittedState.conversationId)
        val conversationId = previousAdmission?.conversationId ?: ensureConversation(submittedState, draftOwner)
        val conversation = requireNotNull(withContext(Dispatchers.IO) { conversationRepo.getConversation(conversationId) }) {
            context.getString(R.string.chat_conversation_unavailable)
        }
        check(submittedState.conversationId == null || submittedState.configurationRevision == conversation.configurationRevision) {
            context.getString(R.string.chat_error_config_changed)
        }
        if (conversation.executionHostBinding != null) {
            val recovered = withContext(Dispatchers.IO) { readRemoteExpertRetry(resolveBoundHost(conversation.executionHostBinding), conversationId) }
            recovered?.let { pendingExpertAdmissionByDraft.restore(draftOwner, it.input) }
        }
        val pending = pendingExpertAdmissionByDraft.beginOrResume(draftOwner, conversationId, text, selectedAgentIds)
        selectedConversationAgentIds.value = pending.selectedAgentIds
        val messageId = pending.messageId
        val manifest = if (conversation.executionHostBinding != null) {
            admitRemoteExpertOnly(conversation, pending, selectedRevisions, selectedMembers)
        } else withContext(Dispatchers.IO) {
            val prior = applicationRuntime.expertMessageSource(conversationId, messageId)
            if (prior != null) {
                check(prior.input.text == text && prior.input.selectedParticipants.map { it.agentId }.toSet() == pending.selectedAgentIds)
                applicationRuntime.admitExpertMessage(prior.input)
            } else {
                val (room, participants) = joinAndResolveExpertParticipants(
                    initialRoom = agentRooms.ensureForConversation(conversationId).room,
                    selectedAgentIds = pending.selectedAgentIds,
                    revisions = selectedRevisions,
                    members = selectedMembers,
                    directoryProvider = agentRooms::directory,
                    joinRoom = agentRooms::join,
                )
                applicationRuntime.admitExpertMessage(AndroidAdmitExpertMessage(conversationId,
                    checkNotNull(applicationRuntime.loadConversationHeader(conversationId)).revision, room.room.id, room.revision,
                    messageId, messageId, text, participants, pending.createdAtMs))
            }
        }
        check(manifest.input.conversationId == conversationId && manifest.input.userMessageId == messageId)
        val persisted = withContext(Dispatchers.IO) { conversationRepo.getActiveMessages(conversationId) }
        val canonical = persisted.singleOrNull { it.id == messageId && it.role == ChatRole.user && it.text == text }
            ?: error("Canonical user message was not visible after admission")
        conversationLoads.invalidate()
        _uiState.update { current ->
            if (current.conversationId != null && current.conversationId != conversationId) current
            else current.copy(
                conversationId = conversationId,
                configurationRevision = conversation.configurationRevision,
                messages = if (current.messages.any { it.id == messageId }) current.messages else current.messages + canonical,
                processingState = ProcessingState.BuildingContext,
                error = null,
            )
        }
        if (conversation.executionHostBinding == null) dispatchExpertManifest(manifest)
        else startRemoteExpertObservation(conversationId)
        composerDrafts.submitted(draftTicket)
        pendingExpertAdmissionByDraft.confirm(draftOwner, pending)
        conversation.executionHostBinding?.let { binding -> withContext(Dispatchers.IO) {
            val configuration = resolveBoundHost(binding)
            if (readRemoteExpertRetry(configuration, conversationId)?.input?.userMessageId == pending.messageId) {
                check(remoteExpertRetryStorage.edit().remove(remoteExpertRetryKey(configuration.expectedHostId, configuration.clientId, conversationId)).commit()) { "Could not finalize the confirmed expert submission" }
            }
        } }
        _uiState.update { if (it.conversationId == conversationId) it.copy(processingState = ProcessingState.Idle, error = null) else it }
    }

    private val remoteExpertRetryStorage by lazy { context.getSharedPreferences("remote-expert-retry-intents", android.content.Context.MODE_PRIVATE) }
    private fun readRemoteExpertRetry(configuration: WebAgentProvider.Config, parent: String): RemoteExpertRetryIntent? =
        remoteExpertRetryStorage.getString(remoteExpertRetryKey(configuration.expectedHostId, configuration.clientId, parent), null)?.let {
            NolaJson.Default.decodeFromString<RemoteExpertRetryIntent>(it).validated(configuration.expectedHostId, configuration.clientId, parent)
        }
    private fun saveRemoteExpertRetry(configuration: WebAgentProvider.Config, intent: RemoteExpertRetryIntent) {
        intent.validated(configuration.expectedHostId, configuration.clientId, intent.input.conversationId)
        val key = remoteExpertRetryKey(configuration.expectedHostId, configuration.clientId, intent.input.conversationId)
        val previous = readRemoteExpertRetry(configuration, intent.input.conversationId)
        require(previous == null || previous == intent) { "An earlier remote expert submission still requires confirmation" }
        check(remoteExpertRetryStorage.edit().putString(key, Json.encodeToString(RemoteExpertRetryIntent.serializer(), intent)).commit()) { "Could not preserve the remote expert submission" }
    }

    private suspend fun admitRemoteExpertOnly(conversation: Conversation,
        pending: PendingCanonicalUserMessageAdmission, revisions: Map<String, Long>, members: Map<String, com.nola.data.repository.RoomParticipant>): AndroidExpertMessageManifest = withContext(Dispatchers.IO) {
        val binding = checkNotNull(conversation.executionHostBinding)
        val configuration = resolveBoundHost(binding)
        val repository = expertRoomRepository(conversation.id)
        val prepared = webAgentProvider.expertMessageRequest("parent", buildJsonObject {
            put("conversation_id", conversation.id); put("title", conversation.title.orEmpty())
        }, configuration)
        val epoch = prepared.getValue("source_store_epoch").jsonPrimitive.content.also { require(it.isNotBlank()) }
        val source = applicationRuntime.conversationSourceOwner(conversation.id)
        if (source is com.nola.data.local.ConversationSourceOwner.Remote) require(source.hostId == configuration.expectedHostId && source.storeEpoch == epoch)
        var remote = com.nola.data.remote.api.decodeRemoteExpertAdmission(webAgentProvider.expertMessageRequest("manifest", buildJsonObject {
            put("conversation_id", conversation.id); put("message_id", pending.messageId)
        }, configuration), configuration.expectedHostId, configuration.clientId, conversation.id, pending.messageId)
        if (remote == null) {
            val saved = readRemoteExpertRetry(configuration, conversation.id)
            require(saved == null || saved.storeEpoch == epoch && saved.input.userMessageId == pending.messageId && saved.input.text == pending.text)
            val input = saved?.input ?: run {
                val initialRoom = NolaJson.Default.decodeFromJsonElement<com.nola.data.repository.ConversationRoomAssociation>(prepared.getValue("room")).room
                val (room, participants) = joinAndResolveExpertParticipants(
                    initialRoom = initialRoom,
                    selectedAgentIds = pending.selectedAgentIds,
                    revisions = revisions,
                    members = members,
                    directoryProvider = repository::directory,
                    joinRoom = repository::join,
                )
                AndroidAdmitExpertMessage(conversation.id, prepared.getValue("parent").jsonObject.getValue("revision").jsonPrimitive.long,
                    room.room.id, room.revision, pending.messageId, pending.messageId, pending.text, participants, pending.createdAtMs)
            }
            val frozen = RemoteExpertRetryIntent(hostId = configuration.expectedHostId, clientId = configuration.clientId, storeEpoch = epoch, input = input)
            saveRemoteExpertRetry(configuration, frozen)
            remote = try { checkNotNull(com.nola.data.remote.api.decodeRemoteExpertAdmission(webAgentProvider.expertMessageRequest("admit", buildJsonObject {
                put("input", Json.encodeToJsonElement(AndroidAdmitExpertMessage.serializer(), input))
            }, configuration), configuration.expectedHostId, configuration.clientId, conversation.id, pending.messageId)) }
            catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
            catch (failure: Exception) {
                if (resolveBoundHost(binding) == configuration && com.nola.data.remote.api.definitiveRemoteExpertRejection(failure, configuration.expectedHostId, configuration.clientId, input) && readRemoteExpertRetry(configuration, conversation.id) == frozen) {
                    check(remoteExpertRetryStorage.edit().remove(remoteExpertRetryKey(configuration.expectedHostId, configuration.clientId, conversation.id)).commit()) { "Could not finalize the rejected original submission" }
                    pendingExpertAdmissionByDraft.confirm(composerDrafts.ownerKey(conversation.id), pending)
                }
                throw failure
            }
        }
        require(remote.manifest.input.text == pending.text && remote.manifest.input.selectedParticipants.map { it.agentId }.toSet() == pending.selectedAgentIds)
        require(remote.parentAdmission.getValue("source_store_epoch").jsonPrimitive.content == epoch && resolveBoundHost(binding) == configuration)
        applicationRuntime.execute(buildJsonObject {
            put("type", "receive_remote_expert_parent_admission"); put("expected_source_host_id", configuration.expectedHostId)
            put("expected_source_store_epoch", epoch); put("admission", remote.parentAdmission)
        })
        remote.manifest
    }

    private var remoteExpertObservation: Job? = null
    private var remoteExpertObservationOwner: String? = null
    private fun startRemoteExpertObservation(parent: String) {
        if (remoteExpertObservationOwner == parent && remoteExpertObservation?.isActive == true) return
        remoteExpertObservation?.cancel(); remoteExpertObservationOwner = parent
        val generation = conversationLoads.currentGeneration()
        remoteExpertObservation = viewModelScope.launch {
            var failures = 0
            while (displayedState.value.conversationId == parent && conversationLoads.currentGeneration() == generation) {
                try {
                    val ongoing = loadRemoteExpertReplies(parent, generation)
                    failures = 0
                    if (!ongoing) break
                    kotlinx.coroutines.delay(750)
                } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                catch (failure: Exception) {
                    if (displayedState.value.conversationId != parent || conversationLoads.currentGeneration() != generation) break
                    composerDrafts.forConversation(parent).notice.value = failure.localizedMessage ?: context.getString(R.string.expert_source_unavailable)
                    failures = (failures + 1).coerceAtMost(5); kotlinx.coroutines.delay(1000L shl failures)
                }
            }
        }
    }

    private fun ensureRemoteExpertChildObservation(parent: String, participant: com.nola.data.repository.RoomParticipant,
        receipt: com.nola.data.repository.RoomSubmission, assistantId: String, configuration: WebAgentProvider.Config): ChatRunSession {
        val key = composerDrafts.ownerKey(participant.contextConversationId)
        val session = runRegistry.session(key, ChatUiState(conversationId = participant.contextConversationId,
            currentModel = ModelInfo("web-host", "Nola Web Host", ModelInfo.ModelSource.WebHost), processingState = ProcessingState.Streaming,
            expertContextOwner = com.nola.domain.model.AgentRoomContextOwner(receipt.input.roomId, participant.id, participant.agentId),
            expertContextParentId = receipt.input.conversationId))
        if (session.initialKey == com.nola.data.remote.api.RemoteRunKey(participant.contextConversationId, checkNotNull(receipt.executionId), assistantId) && session.configuration == configuration) return session
        session.observer.reset(); session.presentationJob?.cancel()
        session.hasCommittedTerminalSeal = false
        session.state.value = session.state.value.copy(currentResponse = "", journalResponse = null, replyProgress = null, activeResponseId = assistantId,
            thinking = "", thinkingFinished = false, hostPermissionQueue = emptyList(),
            agentPermissionRequest = null, agentPermissionAction = null,
            processingState = ProcessingState.Streaming)
        runRegistry.enter(session) {
            session.configuration = configuration
            session.initialKey = com.nola.data.remote.api.RemoteRunKey(participant.contextConversationId, checkNotNull(receipt.executionId), assistantId)
            session.permissionSourceUnconfirmed = true
            startRemoteConversationObservation(participant.contextConversationId)
        }
        session.presentationJob?.cancel()
        session.presentationJob = runRegistry.scope(session).launch {
            session.state.collect { childState ->
                publishConversationExpertReply(parent, participant, receipt, childState.currentResponse,
                    hostPermission = childState.permissionRequest, localPermission = childState.agentPermissionRequest,
                    ownerState = childState, terminalMessage = childState.journalResponse)
            }
        }
        return session
    }

    private suspend fun loadRemoteExpertReplies(parent: String, generation: Long): Boolean = withContext(Dispatchers.IO) {
        val conversation = checkNotNull(conversationRepo.getConversation(parent))
        val binding = checkNotNull(conversation.executionHostBinding); val configuration = resolveBoundHost(binding)
        val repository = expertRoomRepository(parent)
        fun current() = displayedState.value.conversationId == parent && conversationLoads.currentGeneration() == generation
        val visible = displayedState.value.timelineMessages().filter { it.role == ChatRole.user }.map { it.id }
        val rows = mutableMapOf<ExpertParentMessageKey, List<ConversationExpertReply>>()
        var ongoing = false
        for (message in visible) {
            val source = com.nola.data.remote.api.decodeRemoteExpertAdmission(webAgentProvider.expertMessageRequest("manifest", buildJsonObject {
                put("conversation_id", parent); put("message_id", message)
            }, configuration), configuration.expectedHostId, configuration.clientId, parent, message) ?: continue
            val replies = source.manifest.entries.map { entry ->
                val receipt = checkNotNull(repository.submission(source.manifest.input.roomId, entry.childSubmissionId))
                val participant = com.nola.data.repository.RoomParticipant(entry.participant.participantId, entry.participant.agentId,
                    entry.participant.agentRevision, entry.displayName, entry.participant.contextConversationId, true, entry.description)
                require(receipt.contextConversationId == participant.contextConversationId && receipt.selectedParticipantId == participant.id &&
                    receipt.input.conversationId == parent && receipt.input.parentMessageId == message)
                val roomConfiguration = configuration.copy(clientId = "room:${source.manifest.input.roomId}")
                val session = receipt.executionId?.let {
                    withContext(Dispatchers.Main.immediate) {
                        ensureRemoteExpertChildObservation(message, participant, receipt, entry.childAssistantMessageId, roomConfiguration)
                    }
                }
                val canonical = session?.state?.value?.journalResponse ?: conversationRepo.getActiveMessages(participant.contextConversationId)
                    .singleOrNull { it.id == entry.childAssistantMessageId }
                val running = receipt.state in setOf("accepted", "selected", "executing") || (session != null && !session.hasCommittedTerminalSeal)
                ongoing = ongoing || running
                val live = session?.state?.value
                ConversationExpertReply(participant, entry.childSubmissionId, receipt.state, canonical?.text.orEmpty(), message = canonical,
                    hostPermission = live?.permissionRequest, localPermission = live?.agentPermissionRequest,
                    thinking = live?.thinking ?: canonical?.let { com.nola.domain.model.decodeAgentThinkingFromMeta(it.meta) }.orEmpty(),
                    thinkingFinished = !running, isStreaming = running, permissionAction = live?.agentPermissionAction)
            }
            rows[ExpertParentMessageKey(parent, message)] = replies
        }
        require(resolveBoundHost(binding) == configuration)
        if (current()) conversationExpertReplies.update { old -> old.filterKeys { it.conversationId != parent } + rows }
        ongoing
    }

    private fun publishConversationExpertReply(parentId: String, participant: com.nola.data.repository.RoomParticipant,
        submission: com.nola.data.repository.RoomSubmission, text: String,
        hostPermission: HostAgentPermissionRequest? = null, localPermission: AndroidAgentPermissionRequest? = null,
        ownerState: ChatUiState? = null, terminalMessage: ConversationMessage? = null) {
        require(submission.contextConversationId == participant.contextConversationId)
        require(ownerState == null || ownerState.conversationId == participant.contextConversationId)
        require(submission.input.parentMessageId == parentId)
        val parentKey = ExpertParentMessageKey(requireNotNull(submission.input.conversationId), parentId)
        val exactAssistantId = submission.executionId?.let { "$it:assistant" }
        require(terminalMessage == null || (submission.state in setOf("completed", "completed_with_warnings", "blocked", "incomplete", "cancelled", "failed") &&
            terminalMessage.id == exactAssistantId && terminalMessage.conversationId == participant.contextConversationId &&
            terminalMessage.role == ChatRole.assistant))
        val ownerMessage = terminalMessage ?: submission.executionId?.let { ownerState?.exactExpertAssistant(participant.contextConversationId, it) }
        val active = exactAssistantId != null && ownerState?.activeResponseId == exactAssistantId && ownerState?.activeTurnId == submission.executionId
        conversationExpertReplies.update { current ->
            val previous = current[parentKey].orEmpty().singleOrNull {
                it.submissionId == submission.input.submissionId && it.participant.contextConversationId == participant.contextConversationId
            }
            val message = ownerMessage ?: previous?.message?.takeIf { it.id == exactAssistantId && it.conversationId == participant.contextConversationId && it.role == ChatRole.assistant }
            val running = submission.state in setOf("executing", "running")
            val reply = ConversationExpertReply(participant, submission.input.submissionId, submission.state,
                message?.text ?: text.takeIf(String::isNotEmpty) ?: previous?.text.orEmpty(),
                if (ownerState != null) hostPermission.takeIf { active } else previous?.hostPermission.takeIf { running },
                if (ownerState != null) localPermission.takeIf { active } else previous?.localPermission.takeIf { running },
                message = message,
                thinking = if (active) ownerState?.thinking.orEmpty() else message?.let { com.nola.domain.model.decodeAgentThinkingFromMeta(it.meta) }.orEmpty(),
                thinkingFinished = !active || ownerState?.thinkingFinished != false,
                isStreaming = running && active && ownerState?.processingState?.isGenerating == true,
                toolEvents = if (active) ownerState?.toolEvents.orEmpty() else emptyList(),
                permissionAction = if (active) ownerState?.agentPermissionAction else null)
            current + (parentKey to (current[parentKey].orEmpty().filterNot { it.submissionId == reply.submissionId } + reply))
        }
    }
    internal val agentRooms = com.nola.data.repository.AgentRoomRepository(applicationRuntime)
    private fun taskParentRun(task: com.nola.core.AgentCoreTaskHandle, messageId: String): String {
        val parent = checkNotNull(_uiState.value.conversationId)
        var cursor: Long? = null
        var identity: JsonObject? = null
        do {
            val window = applicationRuntime.loadConversationProjectionWindowV1(parent, cursor, 64, 256 * 1024)
            identity = window.assistantJournalHeads.map { it.getValue("identity").jsonObject }
                .singleOrNull { it.getValue("assistant_message_id").jsonPrimitive.content == messageId }
            if (identity != null || !window.hasMore) break
            val next = checkNotNull(window.beforeOrdinal); require(next != cursor); cursor = next
        } while (true)
        val owner = checkNotNull(identity) { "The task's parent journal owner is unavailable" }
        require(owner.getValue("conversation_id").jsonPrimitive.content == parent)
        // Journal identity carries Conversation/Run, not a Core session ID.
        // The handle comes from this conversation's validated Core projection;
        // the Core child-detail/recovery command checks the exact task binding.
        require(_uiState.value.coreTaskProjection.sessionId == task.ownerSessionId)
        return owner.getValue("run_id").jsonPrimitive.content
    }

    internal suspend fun loadTaskChildDetail(task: com.nola.core.AgentCoreTaskHandle, messageId: String, before: Long?): com.nola.domain.projection.ConversationProjectionWindowV1 = withContext(Dispatchers.IO) {
        val parent = checkNotNull(_uiState.value.conversationId)
        val child = checkNotNull(task.lineage.childSessionId)
        val run = taskParentRun(task, messageId)
        val binding = checkNotNull(conversationRepo.getConversation(parent)).executionHostBinding
        val transport = binding?.let { webAgentProvider.journalTransport(resolveBoundHost(it)) }
        val callId = task.lineage.parentCallId
        val message = _uiState.value.messages.singleOrNull { (it.meta?.get("nola.canonicalMessageID") ?: it.id) == messageId }
        val origin = message?.canonicalParts?.filterIsInstance<ConversationProjectionV1.Part.Tool>()
            ?.singleOrNull { it.toolCallId == callId }
        val expertCallId = callId?.takeIf { origin?.capabilityId in setOf("delegate_expert", "expert_exchange") }
        com.nola.data.repository.readTaskChildDetail(parent, run, task.id, child, before, transport != null,
            expertCallId = expertCallId, expertQuery = { command -> expertHistoryCommand(parent, command) }) { command ->
            if (transport != null) transport(command).getValue("result") else applicationRuntime.execute(command)
        }
    }

    internal suspend fun taskRecovery(task: com.nola.core.AgentCoreTaskHandle, messageId: String,
        decision: com.nola.data.local.UnknownEffectRecoveryDecision?, submit: Boolean): Pair<UnknownEffectRecoveryPresentation?, Boolean> = withContext(Dispatchers.IO) {
        val parent = checkNotNull(_uiState.value.conversationId)
        require(conversationRepo.getConversation(parent)?.executionHostBinding == null) {
            context.getString(com.nola.R.string.task_recovery_source_host)
        }
        val owner = buildJsonObject {
            put("parent_conversation_id", parent); put("parent_run_id", taskParentRun(task, messageId)); put("task_id", task.id)
        }
        val child = checkNotNull(task.lineage.childSessionId)
        val raw = applicationRuntime.executeQuery(buildJsonObject { put("type", "inspect_owned_task_recovery"); put("owner", owner) })
        val inspection = raw.takeUnless { it is JsonNull }?.let {
            NolaJson.Default.decodeFromJsonElement<com.nola.data.local.UnknownEffectRecoveryInspection>(it).also { value ->
                require(value.conversationId == child)
                value.validate(child, value.runId, value.assistantMessageId)
            }
        }
        val pending = applicationRuntime.pendingOwnedTaskDecision(owner)
        if (submit) {
            val reply = if (pending != null) {
                require(decision == null) { "Recover the original decision first" }
                applicationRuntime.recoverPendingUnknownEffectDecision(pending)
            } else {
                requireNotNull(decision); requireNotNull(inspection)
                require(decision.choice.kind == com.nola.data.local.UnknownEffectRecoveryChoice.Kind.KeepUnknownBlocked &&
                    decision.conversationId == child && decision.runId == inspection.runId &&
                    decision.invocationConfigDigest == inspection.invocationConfigDigest && decision.targets == inspection.targets)
                decision.validate()
                val result = applicationRuntime.submitMutation(buildJsonObject {
                    put("type", "resolve_owned_task_recovery"); put("owner", owner); put("input", Json.encodeToJsonElement(com.nola.data.local.UnknownEffectRecoveryDecision.serializer(), decision))
                }, decision.resolutionId)
                NolaJson.Default.decodeFromJsonElement<com.nola.data.local.UnknownEffectRecoveryReply>(result).also { it.validate(decision) }
            }
            require(reply.outcome == com.nola.data.local.UnknownEffectRecoveryReply.Outcome.UnknownPreservedBlocked)
            null to true
        } else {
            if (inspection == null && pending == null) null to false else
                UnknownEffectRecoveryPresentation(child, inspection?.runId ?: checkNotNull(pending).decision.runId,
                    0, null, inspection, pending) to false
        }
    }

    private val remoteGoalMutex = kotlinx.coroutines.sync.Mutex()
    internal suspend fun pendingGoalControl(owner: String): Boolean = withContext(Dispatchers.IO) {
        val host = resolveConversationProgressHost(owner) ?: return@withContext false
        context.getSharedPreferences("goal-control-intents", android.content.Context.MODE_PRIVATE)
            .contains("${host.expectedHostId}:$owner")
    }
    internal suspend fun discardPendingGoalControl(owner: String) = withContext(Dispatchers.IO) {
        val host = resolveConversationProgressHost(owner) ?: return@withContext
        val preferences = context.getSharedPreferences("goal-control-intents", android.content.Context.MODE_PRIVATE)
        check(preferences.edit().remove("${host.expectedHostId}:$owner").commit()) {
            context.getString(R.string.goal_operation_failed)
        }
    }

    internal suspend fun submitGoalControl(owner: String, control: JsonObject?): com.nola.data.repository.ConversationProgress =
        withContext(Dispatchers.IO) { remoteGoalMutex.withLock {
            val target = progressTarget(owner)
            if (target == null) {
                val result = checkNotNull(stepLocalGoal(owner, control))
                withContext(Dispatchers.Main) {
                    interruptLocalGoal(owner, result)
                    wakeLocalGoal(owner, result)
                }
                return@withLock conversationProgress.load(owner)
            }
            val host = target.host
            val preferences = context.getSharedPreferences("goal-control-intents", android.content.Context.MODE_PRIVATE)
            val key = "${host.expectedHostId}:$owner"
            val request = control?.let { buildJsonObject {
                put("expected_host_id", host.expectedHostId); put("conversation_id", target.remoteId); put("control", it)
            } }
            com.nola.data.local.submitRecoverableGoalControl(request, host.expectedHostId, target.remoteId,
                expectedSourceStoreEpoch = target.epoch,
                read = { preferences.getString(key, null) },
                write = { value -> check(preferences.edit().apply {
                    if (value == null) remove(key) else putString(key, value)
                }.commit()) { context.getString(R.string.goal_operation_failed) } },
                observe = { webAgentProvider.conversationProgress(target.remoteId, host, target.epoch) },
                transport = { intent ->
                    try {
                        webAgentProvider.goalControl(intent, host)
                    } catch (failure: com.nola.data.remote.api.WebHostStatusException) {
                        if (failure.statusCode == 409 && failure.errorCode == "goal_host_default_unavailable")
                            throw IllegalStateException(context.getString(R.string.goal_host_default_unavailable), failure)
                        throw failure
                    }
                }).copy(conversationId = owner)
        } }

    private val localGoalWakes = mutableMapOf<String, Job>()

    private suspend fun stepLocalGoal(
        owner: String,
        control: JsonObject? = null,
        hostAvailable: Boolean = true,
        expectedRun: String? = null,
    ): JsonObject? = withContext(Dispatchers.IO) {
        if (control == null && hostAvailable) {
            return@withContext applicationRuntime.executeQuery(buildJsonObject {
                put("type", "load_goal_control_observation")
                put("conversation_id", owner)
                put("view", "instruction")
            }).jsonObject
        }
        val conversation = conversationRepo.getConversation(owner) ?: return@withContext null
        if (conversation.executionHostBinding != null ||
            conversation.selectedModelInfo?.source == ModelInfo.ModelSource.WebHost) return@withContext null
        if (control?.get("action")?.jsonPrimitive?.content in setOf("start", "resume")) {
            check(conversation.selectedModelInfo != null) { context.getString(R.string.chat_no_model_selected) }
            withContext(Dispatchers.Main) {
                val state = displayedState.value
                check(state.conversationId == owner && state.taskChildOwner == null && remoteUiForeground &&
                    !state.processingState.blocksInput && !state.permissionBlocksSubmission &&
                    runRegistry.find(composerDrafts.ownerKey(owner))?.runtime?.hasOutstandingGeneration() != true) {
                    context.getString(R.string.chat_previous_turn_settling)
                }
            }
        }
        // Keep the durable operation purely semantic. The actual foreground
        // turn resolves the owner's current model, tools and permissions once.
        val operation = control?.getValue("operationId")?.jsonPrimitive?.content
        val request = buildJsonObject {
            put("type", "step_goal")
            put("conversation_id", owner)
            put("host_available", hostAvailable)
            expectedRun?.let { put("expected_run_id", it) }
            control?.let { put("control", it) }
        }
        applicationRuntime.submitMutation(request, operation?.let { "embedded-goal:$owner:$it" }).jsonObject
    }

    private fun interruptLocalGoal(owner: String, result: JsonObject) {
        val run = result["interrupted_run_id"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content ?: return
        val session = runRegistry.find(composerDrafts.ownerKey(owner)) ?: return
        if (session.state.value.activeResponseId == "$run:assistant") {
            session.runtime.agentTurnHandle()?.requestCancellation("user_requested")
        }
    }

    private fun wakeLocalGoal(owner: String, initial: JsonObject? = null) {
        if (initial != null) localGoalWakes.remove(owner)?.cancel()
        val displayed = displayedState.value
        if (!remoteUiForeground || displayed.conversationId != owner || owner in localGoalWakes ||
            displayed.taskChildOwner != null || displayed.executionHostBinding != null ||
            displayed.currentModel?.source == ModelInfo.ModelSource.WebHost) return
        if (initial?.get("instruction")?.jsonObject?.get("type") == JsonPrimitive("idle")) return
        if (runRegistry.find(composerDrafts.ownerKey(owner))?.runtime?.hasOutstandingGeneration() == true) return
        val wakeJob = viewModelScope.launch(start = kotlinx.coroutines.CoroutineStart.LAZY) {
            try {
                var result = initial ?: stepLocalGoal(owner) ?: return@launch
                while (remoteUiForeground && result["instruction"]?.jsonObject?.get("type") == JsonPrimitive("wait")) {
                    val instruction = result.getValue("instruction").jsonObject
                    val wake = instruction["wake_at_epoch_ms"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.longOrNull ?: return@launch
                    // Re-read the persisted deadline after clock changes or a long sleep.
                    kotlinx.coroutines.delay((wake - System.currentTimeMillis()).coerceIn(250L, 1_800_000L))
                    if (!remoteUiForeground || displayedState.value.conversationId != owner) return@launch
                    result = stepLocalGoal(owner) ?: return@launch
                }
                val instruction = result.getValue("instruction").jsonObject
                if (!remoteUiForeground || displayedState.value.conversationId != owner) return@launch
                if (instruction["type"] == JsonPrimitive("execute_goal")) {
                    val state = displayedState.value
                    if (state.taskChildOwner != null || state.processingState.blocksInput || state.permissionBlocksSubmission ||
                        state.currentModel?.source == ModelInfo.ModelSource.WebHost || state.executionHostBinding != null) return@launch
                    check(state.currentModel != null) { context.getString(R.string.chat_no_model_selected) }
                    check(result["conversation_id"] == JsonPrimitive(owner)) {
                        context.getString(R.string.goal_operation_failed)
                    }
                    // A separate submission never consumes the user's composer draft.
                    dispatchSendMessage(
                        text = instruction.getValue("objective").jsonPrimitive.content,
                        submissionIdentity = UUID.randomUUID().toString().lowercase(),
                        expectedConversationId = owner,
                        goalInstruction = instruction,
                    )
                    return@launch
                }
                if (instruction["type"] !in listOf(JsonPrimitive("execute_run"),JsonPrimitive("needs_user"))) return@launch
                val run = instruction["run_id"]?.takeUnless {it is JsonNull}?.jsonPrimitive?.content ?: return@launch
                if (!remoteUiForeground) return@launch
                val conversation = withContext(Dispatchers.IO) { conversationRepo.getConversation(owner) } ?: return@launch
                // Existing registry/recovery owns the physical model, tools,
                // permission wait, journal projection and terminal seal.
                val targetSession = runRegistry.find(composerDrafts.ownerKey(owner)) ?: runRegistry.session(
                    composerDrafts.ownerKey(owner),
                    ChatUiState(
                        conversationId = conversation.id,
                        configurationRevision = conversation.configurationRevision,
                        currentModel = conversation.selectedModelInfo,
                        executionHostBinding = conversation.executionHostBinding,
                        permissionMode = conversationPermissionMode(conversation.permissionMode, defaultPermissionMode),
                        responseStyleOverride = conversation.promptResponseStyle ?: _uiState.value.responseStyleOverride,
                    ),
                )
                runRegistry.enter(targetSession) { resumeExistingDeviceRun(conversation, run) }
            } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
            catch (failure: Exception) {
                runRegistry.find(composerDrafts.ownerKey(owner))?.state?.update { it.copy(error = failure.message) }
                if (displayedState.value.conversationId == owner) displayedState.update { it.copy(error = failure.message) }
            } finally {
                if (localGoalWakes[owner] === coroutineContext[Job]) localGoalWakes.remove(owner)
            }
        }
        localGoalWakes[owner] = wakeJob
        wakeJob.start()
    }

    private fun pauseLocalGoalsForLifecycle() {
        val waits = localGoalWakes.values.toList()
        localGoalWakes.clear()
        waits.forEach { it.cancel() }
        // Each retained owner is independent of the displayed conversation.
        for (owner in conversationActivity.value.keys) {
            val session = runRegistry.find(composerDrafts.ownerKey(owner)) ?: continue
            if (!session.runtime.hasOutstandingGeneration()) continue
            val run = session.state.value.activeResponseId?.removeSuffix(":assistant") ?: continue
            viewModelScope.launch {
                try {
                    val result = stepLocalGoal(owner, hostAvailable = false, expectedRun = run) ?: return@launch
                    interruptLocalGoal(owner, result)
                } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                catch (failure: Exception) { Log.w("ChatViewModel", "Goal lifecycle pause remains unconfirmed") }
            }
        }
    }

    internal val conversationProgress = com.nola.data.repository.ConversationProgressRepository(applicationRuntime)
    private data class ProgressTarget(val host: WebAgentProvider.Config, val remoteId: String, val epoch: String?)

    private suspend fun progressTarget(owner: String): ProgressTarget? = withContext(Dispatchers.IO) {
        require(owner.isNotBlank())
        val conversation = checkNotNull(conversationRepo.getConversation(owner)) { "Conversation is unavailable" }
        val source = applicationRuntime.conversationSourceOwner(owner)
        val binding = conversation.executionHostBinding
        if (binding == null) {
            check(source == com.nola.data.local.ConversationSourceOwner.Local &&
                conversation.selectedModelInfo?.source != ModelInfo.ModelSource.WebHost)
            return@withContext null
        }
        val host = resolveBoundHost(binding)
        val epoch = when (source) {
            com.nola.data.local.ConversationSourceOwner.Local -> null
            com.nola.data.local.ConversationSourceOwner.Unavailable -> error(context.getString(R.string.goal_operation_failed))
            is com.nola.data.local.ConversationSourceOwner.Remote -> {
                check(source.hostId == host.expectedHostId)
                source.storeEpoch
            }
        }
        val remoteId = _uiState.value.takeIf { it.conversationId == owner }?.v2SessionId?.takeIf(String::isNotBlank)
            ?: readHostSession(host.expectedHostId, owner) ?: owner
        ProgressTarget(host, remoteId, epoch)
    }

    internal suspend fun resolveConversationProgressHost(owner: String): WebAgentProvider.Config? = progressTarget(owner)?.host

    /** Acts on dispatched work where it lives: on the paired computer, or in the Core of this phone. */
    internal suspend fun controlDispatch(owner: String, action: String, id: String, prompt: String?): JsonObject = withContext(Dispatchers.IO) {
        val host = resolveConversationProgressHost(owner)
        if (host != null) {
            val answer = webAgentProvider.controlDispatch(action, id, prompt, host)
            // The list above the composer has to follow what was decided here.
            if (action != "diff") withContext(Dispatchers.Main) { followRemoteWork(owner) }
            return@withContext answer
        }
        val request = buildJsonObject {
            put("type", if (action == "continue") "orchestration_followup" else "orchestration_$action")
            put(if (action == "cancel") "run_id" else "work_id", id)
            put("locale", java.util.Locale.getDefault().toLanguageTag())
            prompt?.let { put("prompt", it) }
        }
        (if (action == "diff") applicationRuntime.executeQuery(request) else applicationRuntime.execute(request)).jsonObject
    }

    internal suspend fun loadConversationProgress(owner: String): com.nola.data.repository.ConversationProgress = withContext(Dispatchers.IO) {
        val target = progressTarget(owner) ?: return@withContext conversationProgress.load(owner)
        val host = target.host
        val progress = webAgentProvider.conversationProgress(target.remoteId, host, target.epoch)
        remoteGoalMutex.withLock {
            val preferences = context.getSharedPreferences("goal-control-intents", android.content.Context.MODE_PRIVATE)
            val key = "${host.expectedHostId}:$owner"
            preferences.getString(key, null)?.let { raw ->
                com.nola.data.local.settleRemoteGoalReceipt(Json.parseToJsonElement(raw).jsonObject, host.expectedHostId, progress, target.epoch) {
                    check(preferences.edit().remove(key).commit()) { context.getString(R.string.goal_operation_failed) }
                }
            }
        }
        progress.copy(conversationId = owner)
    }

    internal val roomSubmissions = androidx.compose.runtime.mutableStateMapOf<String, List<com.nola.data.repository.RoomSubmission>>()
    private val activeRoomDispatches = mutableSetOf<String>()

    private suspend fun awaitExpertRunSession(contextId: String): ChatRunSession = kotlinx.coroutines.withTimeout(30_000) {
        while (true) {
            val loaded = runRegistry.find(composerDrafts.ownerKey(contextId))
            if (loaded != null && !loaded.loadingPresentation && loaded.state.value.conversationId == contextId) return@withTimeout loaded
            kotlinx.coroutines.delay(25)
        }
        @Suppress("UNREACHABLE_CODE") error("context unavailable")
    }

    private suspend fun dispatchRoomSubmission(room: com.nola.data.repository.AgentRoomSnapshot,
        accepted: com.nola.data.repository.RoomSubmission) {
        if (!activeRoomDispatches.add(accepted.input.submissionId)) return
        var current = accepted
        var permissionMirror: Job? = null
        try {
            if (current.state == "accepted") {
                val ownerHostId = current.input.conversationId?.let { id ->
                    withContext(Dispatchers.IO) {
                        conversationRepo.getConversation(id)?.executionHostBinding?.let { binding ->
                            runCatching { resolveBoundHost(binding).expectedHostId }.getOrNull()
                        }
                    }
                }
                current = roomCoordinator.select(room, current, remoteHostId = ownerHostId)
            }
            if (current.state !in setOf("selected", "executing")) return
            val contextId = requireNotNull(current.contextConversationId)
            val existingRunId = current.executionId ?: current.input.submissionId
            if (exactExpertRunExists(contextId, existingRunId)) {
                current = withContext(Dispatchers.IO) { checkNotNull(agentRooms.submission(room.room.id, current.input.submissionId)) }
                check(current.contextConversationId == contextId && current.executionId == existingRunId)
                loadConversation(contextId, background = true)
            } else {
            val preparedResend = withContext(Dispatchers.IO) { applicationRuntime.loadPreparedEditedResend(contextId) }
            if (preparedResend != null && preparedResend.admittedRunId == null) {
                preparedResend.requireIdentity()
                check(preparedResend.runId == current.input.submissionId)
                val frozenModel = agentTurnService.captureEditedResendModel(preparedResend.source.model)
                withContext(Dispatchers.IO) {
                    if (agentRooms.executionIntent(current) == null) {
                        val target = checkNotNull(conversationRepo.getConversation(contextId))
                        conversationRepo.selectModel(contextId, frozenModel.model, frozenModel.parameters, target.configurationRevision)
                    }
                }
            }
            loadConversation(contextId, background = true)
            val session = awaitExpertRunSession(contextId)
            check(!session.state.value.processingState.blocksInput)
            check(!session.runtime.hasOutstandingGeneration())
            val snapshot = session.state.value
            val parent = withContext(Dispatchers.IO) { conversationRepo.getActiveMessages(contextId).lastOrNull()?.id }
            val manifestEntry = current.input.parentMessageId?.let { parentId -> withContext(Dispatchers.IO) {
                val manifest = checkNotNull(applicationRuntime.expertMessageSource(checkNotNull(current.input.conversationId), parentId)) {
                    "The complete expert source manifest is unavailable"
                }
                manifest.entries.single { it.childSubmissionId == current.input.submissionId }.also {
                    check(it.participant.contextConversationId == contextId &&
                        (preparedResend != null || it.contextConfigurationRevision == snapshot.configurationRevision))
                }
            } }
            val capturedExpertModel = if (manifestEntry != null && preparedResend == null) {
                val profileId = manifestEntry.modelDeclaration.getValue("profile_id").jsonPrimitive.content
                val revision = manifestEntry.modelDeclaration.getValue("profile_revision").jsonPrimitive.longOrNull
                val candidate = modelRepo.listConfiguredModels().singleOrNull { it.profileId == profileId && it.profileRevision == revision }
                    ?: error("The original expert model declaration is no longer available")
                val parameters = com.nola.data.repository.readExpertConversationParameters(
                    manifestEntry.defaults,
                    candidate,
                    manifestEntry.modelDeclaration.getValue("parameters").jsonObject,
                )
                agentTurnService.captureModel(candidate, parameters)
            } else null
            // Inherited expert contexts intentionally have no selected model.
            // The complete manifest's resolved declaration is the authority.
            val executionModel = capturedExpertModel?.model ?: checkNotNull(snapshot.currentModel) {
                "The original expert model declaration is unavailable"
            }
            val (executionProfileId, executionProfileRevision) = if (executionModel.source == ModelInfo.ModelSource.Local) {
                val localProfile = withContext(Dispatchers.IO) { applicationRuntime.modelProfile(executionModel.id) }
                (executionModel.profileId ?: localProfile?.id ?: executionModel.id) to
                    (executionModel.profileRevision ?: localProfile?.revision ?: 0L)
            } else {
                requireNotNull(executionModel.profileId) to requireNotNull(executionModel.profileRevision)
            }
            val persisted = withContext(Dispatchers.IO) { agentRooms.executionIntent(current) }
            val intent = persisted ?: buildJsonObject {
                put("execution_id", manifestEntry?.childSubmissionId ?: UUID.randomUUID().toString())
                put("envelope", buildJsonObject {
                    put("kind", "native"); put("platform", "android")
                    put("conversation_configuration_revision", requireNotNull(snapshot.configurationRevision))
                    put("model_profile_id", executionProfileId); put("model_profile_revision", executionProfileRevision)
                    put("expected_parent_message_id", parent?.let(::JsonPrimitive) ?: JsonNull); put("text", current.input.text)
                })
            }
            val envelope = intent.getValue("envelope").jsonObject
            check(envelope["platform"]?.jsonPrimitive?.content == "android"
                && envelope["conversation_configuration_revision"]?.jsonPrimitive?.longOrNull == snapshot.configurationRevision
                && envelope["model_profile_id"]?.jsonPrimitive?.content == executionProfileId
                && envelope["model_profile_revision"]?.jsonPrimitive?.longOrNull == executionProfileRevision
                && envelope["expected_parent_message_id"] == (parent?.let(::JsonPrimitive) ?: JsonNull))
            if (persisted == null) current = withContext(Dispatchers.IO) { agentRooms.prepareExecution(current, intent) }
            val claim = withContext(Dispatchers.IO) { agentRooms.claimExecution(current) }
            current = claim.submission
            if (current.state != "executing") return
            if (claim.dispatchPermitted) {
                runRegistry.enter(session) { sendMessage(current.input.text, submissionIdentity = requireNotNull(current.executionId),
                    canonicalUserMessageId = manifestEntry?.childUserMessageId, editedResend = preparedResend,
                    capturedExpertModel = capturedExpertModel) }
            } else {
                // An existing reservation is observation authority, never a new
                // dispatch grant. Its original owner recovers an admitted Run;
                // without one, reconcile below keeps the outcome unconfirmed.
                restoreExistingRoomExecution(current.executionId, contextId,
                    executionExists = { withContext(Dispatchers.IO) { agentRooms.hasExecution(it) } },
                    loadConversationOwner = { loadConversation(it, background = true) })
            }
            }
            val dispatchedSession = awaitExpertRunSession(contextId)
            val parentId = accepted.input.parentMessageId
            permissionMirror = parentId?.let { anchor -> viewModelScope.launch {
                dispatchedSession.state.collect { ownerState ->
                    val currentSubmission = roomSubmissions[room.room.id].orEmpty()
                        .firstOrNull { it.input.submissionId == accepted.input.submissionId }?.takeIf { it.revision >= current.revision } ?: current
                    publishConversationExpertReply(anchor, room.room.participants.single { it.id == currentSubmission.selectedParticipantId },
                        currentSubmission, "", ownerState.permissionRequest, ownerState.agentPermissionRequest, ownerState)
                }
            } }
            while (true) {
                val observed = withContext(Dispatchers.IO) { agentRooms.observeExecution(current) }
                current = observed
                roomSubmissions[room.room.id] = mergeRoomSubmissions(room.room.id, roomSubmissions[room.room.id].orEmpty(), listOf(current))
                val participant = room.room.participants.singleOrNull { it.id == current.selectedParticipantId }
                val parentId = current.input.parentMessageId
                if (participant != null && parentId != null) {
                    val ownerState = dispatchedSession.state.value
                    publishConversationExpertReply(parentId, participant, current, "", ownerState.permissionRequest, ownerState.agentPermissionRequest, ownerState)
                }
                if (current.state != "executing") {
                    // The receipt can seal before the journal presentation consumes its
                    // last batch. Stop the live writer, then reconcile the exact durable
                    // assistant through the existing canonical projector. Never freeze
                    // the last sampled preview as the completed answer.
                    permissionMirror?.cancel()
                    permissionMirror?.join()
                    if (participant != null && parentId != null && current.executionId != null) {
                        val exact = withContext(Dispatchers.IO) {
                            conversationRepo.getActiveMessages(contextId).singleOrNull {
                                it.id == "${current.executionId}:assistant" && it.conversationId == contextId && it.role == ChatRole.assistant
                            }
                        }
                        if (current.state == "completed") {
                            checkNotNull(exact) { "The exact completed expert assistant is unavailable" }
                        }
                        publishConversationExpertReply(parentId, participant, current, "", terminalMessage = exact)
                    }
                    break
                }
                kotlinx.coroutines.delay(1000)
            }
        } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
        catch (error: Exception) {
            Log.w("NolaExpertDispatch", "Expert dispatch failed", error)
            val freshPrepared = current.contextConversationId?.let { withContext(Dispatchers.IO) { applicationRuntime.loadPreparedEditedResend(it) } }
            if (current.state != "executing" && freshPrepared == null) runCatching {
                current = withContext(Dispatchers.IO) { agentRooms.fail(current, if (current.state == "accepted") "routing_failed" else "execution_unavailable") }
            }
        } finally {
            withContext(kotlinx.coroutines.NonCancellable) {
                runCatching { refreshRoomSubmissions(room.room.id, accepted.input.conversationId) }
            }
            permissionMirror?.cancel()
            activeRoomDispatches.remove(accepted.input.submissionId)
        }
    }

    internal suspend fun refreshRoomSubmissions(roomId: String, parentConversationId: String?) {
        val (values, exchanges) = withContext(Dispatchers.IO) {
            val submissions = agentRooms.submissions(roomId).map { value ->
                if (value.state == "executing") runCatching { agentRooms.observeExecution(value) }.getOrDefault(value) else value
            }
            val parent = parentConversationId ?: submissions.mapNotNull { it.input.conversationId }.distinct().singleOrNull()
            val peerList = if (parent != null && agentRooms.forConversation(parent)?.roomId == roomId) {
                agentRooms.peerExchanges(parent).getValue("exchanges").jsonArray.map { it.jsonObject }
            } else emptyList()
            submissions to peerList
        }
        roomSubmissions[roomId] = mergeRoomSubmissions(roomId, roomSubmissions[roomId].orEmpty(), values)
        roomSubmissions[roomId].orEmpty().filter { it.state in setOf("accepted", "selected", "executing") && it.input.submissionId !in activeRoomDispatches }.forEach { value ->
            viewModelScope.launch {
                try {
                    withContext(Dispatchers.IO) { agentRooms.load(roomId) }?.let { dispatchRoomSubmission(it, value) }
                } catch (cancelled: kotlinx.coroutines.CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    Log.e("ChatViewModel", "Room submission dispatch failed", error)
                }
            }
        }
        exchanges.mapNotNull { exchange ->
            exchange["target"]?.jsonObject?.get("context_conversation_id")?.jsonPrimitive?.contentOrNull
                ?.takeIf(String::isNotBlank)
        }.distinct().forEach { childContextId ->
            if (runRegistry.find(composerDrafts.ownerKey(childContextId)) == null) {
                loadConversation(childContextId, background = true)
            }
        }
    }

    /** This editor's directory is the local Store, never a paired Host mirror. */
    internal data class ExpertEditorScope(val remote: Boolean, val models: List<ModelInfo>, val defaultProfileId: String?, val efforts: Map<String, List<String>>, val sourceIdentity: String = "local", val storeEpoch: String? = null,
        val executors: List<com.nola.data.remote.dto.ExecutionBackendDto> = emptyList())
    internal suspend fun expertEditorScope(): ExpertEditorScope = withContext(Dispatchers.IO) {
        val state = displayedState.value
        val binding = state.conversationId?.let { conversationRepo.getConversation(it)?.executionHostBinding } ?: state.executionHostBinding
        if (binding == null) return@withContext ExpertEditorScope(false, state.availableModels, null, emptyMap())
        val configuration = resolveBoundHost(binding)
        val settings = checkNotNull(webAgentProvider.fetchHostAgentSettings(configuration)) { "The expert Host model catalog is unavailable" }
        require(resolveBoundHost(binding) == configuration)
        val epoch = settings.sourceStoreEpoch?.takeIf { it.isNotBlank() } ?: error("The Host source catalog is unavailable; update or reconnect it")
        val source = state.conversationId?.let { applicationRuntime.conversationSourceOwner(it) }
        if (source is com.nola.data.local.ConversationSourceOwner.Remote) require(source.hostId == configuration.expectedHostId && source.storeEpoch == epoch)
        val models = settings.modelProfiles.map { ModelInfo(it.modelName, it.displayName, ModelInfo.ModelSource.Cloud,
            profileId = it.profileId, profileRevision = it.revision, executionCapabilitiesDeclared = false) }
        val efforts = settings.modelProfiles.associate { it.profileId to it.reasoning?.takeIf { it.control == "effort" }?.efforts.orEmpty()
            .filter { value -> value in listOf("none", "minimal", "low", "medium", "high", "xhigh", "max") }.distinct() }
        ExpertEditorScope(true, models, settings.defaultChatModelResolution?.takeIf { it.kind == "resolved" }?.profileId, efforts,
            JsonArray(listOf(configuration.expectedHostId, configuration.clientId, epoch).map(::JsonPrimitive)).toString(), epoch, settings.executionBackends)
    }

    internal suspend fun readableExpertTemplates(localDirectory: Boolean = false): com.nola.data.local.ReadableExpertTemplateCatalog = withContext(Dispatchers.IO) {
        if (localDirectory) return@withContext applicationRuntime.readableExpertTemplates()
        val state = displayedState.value
        val binding = state.conversationId?.let { conversationRepo.getConversation(it)?.executionHostBinding } ?: state.executionHostBinding
        require(binding == null) { "The connected Host custom-template catalog is unavailable; built-in roles remain available" }
        applicationRuntime.readableExpertTemplates()
    }

    internal suspend fun expertDefaultReasoningEfforts(): List<String> = withContext(Dispatchers.IO) {
        try {
            val profiles = applicationRuntime.listModelProfiles()
            val preference = applicationRuntime.productSetting("chat.default_model")?.valueJson
            val resolved = applicationRuntime.executeQuery(expertDefaultModelResolutionCommand(profiles, preference))
            val profileId = resolvedExpertDefaultProfileId(resolved) ?: return@withContext emptyList()
            modelParamsStore.parameterSnapshot(profileId).reasoningEfforts
        } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
        catch (_: Exception) { emptyList() }
    }

    val conversationListError = MutableStateFlow<String?>(null)
    // One directory for every run. A retained chat must never replace it with an
    // older list when it publishes a streaming snapshot or becomes visible again.
    // null means no Core snapshot yet. Keep the last snapshot visible across refreshes.
    private val directory = MutableStateFlow<List<Conversation>?>(null)
    val conversationCatalog = directory.asStateFlow()
    internal val conversationPreviews = MutableStateFlow<Map<String, ConversationPreview>>(emptyMap())
    val conversationExperts = MutableStateFlow<Map<String, List<String>>>(emptyMap())
    val conversationActivity = MutableStateFlow<Map<String, ChatUiState>>(emptyMap())
    private var directoryGeneration = 0L
    private val organizationWrites = mutableSetOf<String>()
    private suspend fun setShelf(row: Conversation, change: ConversationShelf.Change) {
        val binding = row.executionHostBinding
        if (binding != null) {
            val host = resolveBoundHost(binding)
            val pins = webAgentProvider.conversationPins(host)
            val remoteId = readHostSession(host.expectedHostId, row.id) ?: row.id
            pins.set(remoteId, requireNotNull(pins.read(listOf(remoteId))[remoteId]).revision, change)
        } else {
            val snapshot = withContext(Dispatchers.IO) {
                applicationRuntime.patchConversationConfiguration(row.id, row.configurationRevision,
                    buildJsonObject { put(change.field, change.on) }.toString()).requireCommitted()
            }
            check(snapshot[change.field] == JsonPrimitive(change.on))
            updateChat { state ->
                if (state.conversationId == row.id && state.configurationRevision == row.configurationRevision)
                    state.copy(configurationRevision = row.configurationRevision + 1) else state
            }
        }
    }

    /** Pin or archive. Core keeps the two apart and tells every other client. */
    fun shelve(id: String, change: ConversationShelf.Change) {
        val row = conversationCatalog.value?.firstOrNull { it.id == id } ?: return
        if (!organizationWrites.add(id)) return
        viewModelScope.launch {
            val failure = try {
                withContext(Dispatchers.IO) { setShelf(row, change) }
                null
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                context.getString(R.string.chat_save_failed)
            } finally {
                organizationWrites.remove(id)
            }
            refreshDirectory(failure)
        }
    }

    /**
     * Hand the chats archived on this phone alone to Core, once each. Only the
     * [ready] rows show their state in Core. A chat on a computer that is out of
     * reach waits for a later refresh.
     */
    private suspend fun moveLocalArchiveToCore(rows: List<Conversation>, ready: Set<String>) {
        val saved = prefs.localArchive()
        if (saved.isEmpty() || !movingLocalArchive.compareAndSet(false, true)) return
        try {
            val waiting = saved.toMutableSet().apply { retainAll(rows.mapTo(mutableSetOf()) { it.id }) }
            var moved = false
            for (row in rows) {
                if (row.id !in waiting || row.id !in ready) continue
                if (!row.shelf.archived && !row.shelf.pinned) {
                    if (runCancellable { withContext(Dispatchers.IO) { setShelf(row, ConversationShelf.Change.archived(true)) } }.isFailure) continue
                    moved = true
                }
                waiting -= row.id
            }
            prefs.keepLocalArchive(waiting)
            if (moved) refreshDirectory(null)
        } finally { movingLocalArchive.set(false) }
    }
    private val movingLocalArchive = java.util.concurrent.atomic.AtomicBoolean()

    private suspend fun loadConversationExpertReplies(conversationId: String) {
        if (withContext(Dispatchers.IO) { conversationRepo.getConversation(conversationId)?.executionHostBinding != null }) {
            startRemoteExpertObservation(conversationId); return
        }
        val generation = conversationLoads.currentGeneration()
        fun current() = _uiState.value.conversationId == conversationId && conversationLoads.isCurrent(generation)
        val repliesAtReadStart = conversationExpertReplies.value
        val visibleParents = _uiState.value.takeIf { it.conversationId == conversationId }
            ?.timelineMessages()?.filter { it.role == ChatRole.user }?.map { it.id }?.toSet().orEmpty()
        val visibleKeys = visibleParents.mapTo(mutableSetOf()) { ExpertParentMessageKey(conversationId, it) }
        val association = withContext(Dispatchers.IO) { agentRooms.forConversation(conversationId) } ?: run {
            if (current()) {
                conversationExpertReplies.update { latest -> latest.filter { (key, value) ->
                    key !in visibleKeys || value !== repliesAtReadStart[key]
                } }
                resumableExpertMessages.value = emptySet()
            }
            return
        }
        if (!current()) return
        val participants = association.room.room.participants.associateBy { it.id }
        val submissions = withContext(Dispatchers.IO) {
            visibleParents.flatMap { parent ->
                val manifest = applicationRuntime.expertMessageSource(conversationId, parent) ?: return@flatMap emptyList()
                check(manifest.input.conversationId == conversationId && manifest.input.userMessageId == parent &&
                    manifest.input.roomId == association.roomId && manifest.entries.map { it.participant } == manifest.input.selectedParticipants)
                manifest.entries.map { entry ->
                    checkNotNull(agentRooms.submission(association.roomId, entry.childSubmissionId)).also {
                        check(it.input.parentMessageId == parent && it.input.conversationId == conversationId &&
                            it.contextConversationId == entry.participant.contextConversationId && it.selectedParticipantId == entry.participant.participantId)
                    }
                }
            }
        }
        if (!current()) return
        val resume = mutableSetOf<String>()
        val restored = mutableMapOf<ExpertParentMessageKey, MutableList<ConversationExpertReply>>()
        for (original in submissions) {
            val parent = original.input.parentMessageId ?: continue
            if (parent !in visibleParents || original.input.conversationId?.let { it != conversationId } == true) continue
            val participantId = original.selectedParticipantId ?: original.input.participantId ?: continue
            val participant = participants[participantId] ?: continue
            if (original.selectedParticipantId != null && participant.id != original.selectedParticipantId) continue
            if (original.contextConversationId != participant.contextConversationId) continue
            val current = if (original.state == "executing") runCatching {
                withContext(Dispatchers.IO) { agentRooms.observeExecution(original) }
            }.getOrDefault(original) else original
            if (original.state in setOf("selected", "executing") && !exactExpertRunExists(participant.contextConversationId, original.input.submissionId)) resume += parent
            val response = current.executionId?.let { executionId -> runCatching { withContext(Dispatchers.IO) {
                conversationRepo.getActiveMessages(participant.contextConversationId)
                    .singleOrNull { it.id == "$executionId:assistant" }
            } }.getOrNull() }
            restored.getOrPut(ExpertParentMessageKey(conversationId, parent)) { mutableListOf() } += ConversationExpertReply(participant,
                current.input.submissionId, current.state, response?.text.orEmpty(), message = response,
                thinking = response?.let { com.nola.domain.model.decodeAgentThinkingFromMeta(it.meta) }.orEmpty())
            if (current.state == "executing" && current.executionId != null && exactExpertRunExists(participant.contextConversationId, current.executionId)) {
                viewModelScope.launch { dispatchRoomSubmission(association.room, current) }
            }
        }
        if (current()) {
            conversationExpertReplies.update { latest ->
                if (!current()) latest else latest.filterKeys { it !in visibleKeys } + restored.mapValues { (key, rows) ->
                    rows.map { restoredReply ->
                        val live = latest[key].orEmpty().singleOrNull { it.submissionId == restoredReply.submissionId }
                        val before = repliesAtReadStart[key].orEmpty().singleOrNull { it.submissionId == restoredReply.submissionId }
                        // A suspended disk read cannot overwrite newer exact-child journal presentation.
                        if (live != null && live !== before) live else restoredReply
                    }
                }
            }
            resumableExpertMessages.value = resume
        }
    }

    private suspend fun exactExpertRunExists(owner: String, run: String): Boolean = withContext(Dispatchers.IO) {
        val value = applicationRuntime.executeQuery(buildJsonObject {
            put("type", "load_exact_run_invocation"); put("conversation_id", owner); put("expected_run_id", run); put("assistant_message_id", "$run:assistant")
        })
        if (value == JsonNull) false else {
            val fields = value.jsonObject
            check(fields.getValue("conversation_id").jsonPrimitive.content == owner && fields.getValue("run_id").jsonPrimitive.content == run &&
                fields.getValue("assistant_message_id").jsonPrimitive.content == "$run:assistant")
            true
        }
    }

    fun resumeOriginalExpertMessage(messageId: String) {
        val owner = _uiState.value.conversationId ?: return
        if (messageId !in resumableExpertMessages.value || resumingExpertMessage.value != null) return
        val generation = conversationLoads.currentGeneration()
        fun current() = _uiState.value.conversationId == owner && conversationLoads.isCurrent(generation)
        resumingExpertMessage.value = messageId
        viewModelScope.launch {
            try {
                val original = withContext(Dispatchers.IO) { checkNotNull(applicationRuntime.expertMessageSource(owner, messageId)) }
                check(original.input.conversationId == owner && original.input.userMessageId == messageId)
                if (!current()) return@launch
                val prepared = withContext(Dispatchers.IO) { applicationRuntime.loadPreparedExpertResend(owner) }
                if (prepared != null) {
                    check(prepared.input.targetConversationId == owner && prepared.parentMessageId == messageId &&
                        prepared.entries.map { it.prepared.runId } == original.entries.map { it.childSubmissionId })
                    // The prepared child factory retains the original model,
                    // instructions, IDs and fresh target policy through dispatch.
                    if (current()) dispatchExpertManifest(original)
                } else {
                    if (!current()) return@launch
                    val plan = withContext(Dispatchers.IO) { applicationRuntime.admitExpertMessage(original.input) }
                    check(plan.input == original.input && plan.entries.map { it.childSubmissionId } == original.entries.map { it.childSubmissionId })
                    val room = withContext(Dispatchers.IO) { checkNotNull(agentRooms.load(plan.input.roomId)) }
                    val receipts = withContext(Dispatchers.IO) { plan.entries.map { entry ->
                        checkNotNull(agentRooms.submission(plan.input.roomId, entry.childSubmissionId)).also {
                            check(it.input.parentMessageId == messageId && it.contextConversationId == entry.participant.contextConversationId &&
                                it.selectedParticipantId == entry.participant.participantId)
                        }
                    } }
                    for (receipt in receipts) {
                        if (!current()) return@launch
                        val context = checkNotNull(receipt.contextConversationId)
                        if (receipt.state in setOf("selected", "executing")) viewModelScope.launch { dispatchRoomSubmission(room, receipt) }
                    }
                }
                if (current()) loadConversationExpertReplies(owner)
            } catch (cancel: kotlinx.coroutines.CancellationException) { throw cancel }
            catch (failure: Exception) { if (current()) _uiState.update { it.copy(error = failure.message ?: "Original expert recovery was rejected") } }
            finally { if (resumingExpertMessage.value == messageId) resumingExpertMessage.value = null }
        }
    }

    // The row's LaunchedEffect owns this work. Leaving the list, changing the
    // host or receiving a newer lastActiveAt cancels the old projection read.
    suspend fun loadConversationPreview(conversation: Conversation) {
        val id = conversation.id
        try {
            val preview = withContext(Dispatchers.IO) {
                val reference = if (conversation.executionHostBinding != null) hostSessionReference(id) else null
                if (reference != null && reference["handoff"] == JsonPrimitive(true)) {
                    return@withContext ConversationPreview(bookmarkHostId = reference["host"]?.jsonPrimitive?.contentOrNull)
                }
                val text = applicationRuntime.conversationPreview(id)
                    .ifBlank { reference?.get("preview")?.jsonPrimitive?.contentOrNull.orEmpty() }
                ConversationPreview(text)
            }
            conversationPreviews.update { if (it[id] == preview) it else it + (id to preview) }
        } catch (cancel: kotlinx.coroutines.CancellationException) { throw cancel }
        catch (_: Exception) { /* A missing preview must not prevent opening the conversation. */ }
        // Read the existing association only; opening a list must never create a room.
        try {
            val names = withContext(Dispatchers.IO) {
                agentRooms.forConversation(id)?.room?.room?.participants.orEmpty()
                    .filter { it.active }.map { it.displayName }.distinct()
            }
            if (conversationCatalog.value?.any { it.id == id } == true) {
                conversationExperts.update { if (it[id] == names) it else it + (id to names) }
            }
        } catch (cancel: kotlinx.coroutines.CancellationException) { throw cancel }
        catch (_: Exception) { /* Unavailable identities are omitted, never inferred. */ }
    }

    private val runRegistry by lazy { ChatRunRegistry(viewModelScope, agentTraceRepository, generationCompleted = { session ->
        val conversationId = session.runtime.conversationOwner
        if (session.completedForQueue) advanceQueuedAfterSuccess(session)
        if (conversationId != null) viewModelScope.launch(Dispatchers.Main) {
            // Leave the completed Run thread-local before inspecting the selected conversation.
            try { wakeIdleQueuedUiInput(conversationId); wakeLocalGoal(conversationId) }
            catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
            catch (error: Exception) {
                if (displayedState.value.conversationId == conversationId) {
                    displayedState.update { it.copy(error = error.message) }
                }
            }
        }
    }, sealedRunObserved = { session ->
        session.runtime.conversationOwner?.let { owner -> viewModelScope.launch(Dispatchers.Main) { wakeLocalGoal(owner) } }
    }, shown = { key -> displayedState.value.takeIf { composerDrafts.ownerKey(it.conversationId) == key } }) { session, snapshot ->
        snapshot.conversationId?.let { id -> conversationActivity.update { it + (id to snapshot) } }
        if (composerDrafts.ownerKey(displayedState.value.conversationId) == session.ownerKey) {
            displayedState.value = snapshot
            syncDisplayedStreamingState(snapshot, session.v2DeltaCoalescer)
        }
    } }
    private val executionSession: ChatRunSession get() = runRegistry.current
        ?: runRegistry.session(composerDrafts.ownerKey(displayedState.value.conversationId), displayedState.value)
    private val executionScope get() = runRegistry.current?.let(runRegistry::scope) ?: viewModelScope
    private val _uiState get() = runRegistry.current?.state ?: displayedState

    /**
     * Changes the chat on the screen: its settings, its folder, a message above it. A reply in progress
     * publishes its own copy of the chat, so it gets the change too. Else its next word would undo it.
     */
    private fun updateChat(change: (ChatUiState) -> ChatUiState) {
        runRegistry.current?.let { it.state.update(change); return }
        displayedState.update(change)
        val shown = displayedState.value.conversationId ?: return
        runRegistry.live(composerDrafts.ownerKey(shown))?.state?.update { state ->
            change(state).takeIf { it.conversationId == state.conversationId } ?: state
        }
    }

    private fun isExecutionCurrent(generation: Long): Boolean = runRegistry.current?.let { !it.retired }
        ?: conversationLoads.isCurrent(generation)
    val uiState: StateFlow<ChatUiState> = displayedState.asStateFlow()
    private val _streamingState = MutableStateFlow(StreamingTurnState())
    val streamingState: StateFlow<StreamingTurnState> = _streamingState.asStateFlow()

    private fun syncDisplayedStreamingState(state: ChatUiState, coalescer: V2StreamDeltaCoalescer? = null) {
        val isGenerating = state.processingState.isGenerating
        // Queue and settings updates also publish ChatUiState. Keep the answer,
        // public reasoning and offsets from the same, newer paced frame.
        val shown = _streamingState.value
        if (isGenerating && coalescer?.hasPresentedDeltas(state, shown) == true) {
            _streamingState.value = shown.copy(activeToolEvents = state.toolEvents)
            return
        }
        _streamingState.value = if (!isGenerating && state.currentResponse.isEmpty() && state.thinking.isEmpty() && state.toolEvents.isEmpty()) {
            StreamingTurnState(conversationId = state.conversationId)
        } else {
            StreamingTurnState(
                currentResponse = state.currentResponse,
                thinking = state.thinking,
                thinkingFinished = state.thinkingFinished,
                replyProgress = state.replyProgress,
                activeToolEvents = state.toolEvents,
                isStreaming = isGenerating,
                conversationId = state.conversationId,
                assistantMessageId = state.activeResponseId,
            )
        }
    }

    private var defaultPermissionMode = com.nola.core.AndroidAgentPermissionMode.WorkspaceAuto

    private val conversationLoads = ConversationLoadCoordinator()
    private val turnRuntime get() = executionSession.runtime
    private val permissionSession get() = executionSession.permission
    private val remoteTaskObservation get() = executionSession.taskObservation
    private val remoteConversationObserver get() = executionSession.observer
    private var remoteObservationConfiguration: WebAgentProvider.Config?
        get() = executionSession.configuration
        set(value) { executionSession.configuration = value }
    private var remoteObservationInitialKey: com.nola.data.remote.api.RemoteRunKey?
        get() = executionSession.initialKey
        set(value) { executionSession.initialKey = value }
    private var remoteObservationVisibleHeads: List<JsonObject>
        get() = executionSession.visibleHeads
        set(value) { executionSession.visibleHeads = value }
    private var remoteSubmissionIntent: com.nola.data.remote.api.RemoteSubmissionIntent?
        get() = executionSession.submission
        set(value) { executionSession.submission = value }
    private var remoteSubmissionAdmitted: Boolean
        get() = executionSession.admitted
        set(value) { executionSession.admitted = value }
    private var remoteAdmissionReceipt: com.nola.data.remote.api.RemoteSubmissionReceipt?
        get() = executionSession.receipt
        set(value) { executionSession.receipt = value }
    private val traceCoordinator get() = executionSession.trace
    private val agentPermissionBroker = agentTurnService.permissionBroker
    private val agentHostExecutor = agentTurnService.hostExecutor
    private var remoteJournalTurn: com.nola.data.local.AndroidJournalTurn?
        get() = executionSession.journalTurn
        set(value) { executionSession.journalTurn = value }
    private var remoteJournalTransport: (suspend (JsonObject) -> JsonObject)?
        get() = executionSession.journalTransport
        set(value) { executionSession.journalTransport = value }
    private var remoteJournalProjection: com.nola.domain.projection.ConversationProjectionV1?
        get() = executionSession.journalProjection
        set(value) { executionSession.journalProjection = value }
    private var healthConnectionState: UnifiedDataSourceConnectionState =
        UnifiedDataSourceConnectionState.NeedsPermission

    internal val composerDrafts = ConversationComposerDrafts(
        ConversationDraftRepository(
            java.io.File(context.noBackupFilesDir, "conversation-drafts"),
            "${context.packageName}.fileprovider",
            runtimeBridge = applicationRuntime,
        ),
        missingAttachmentsNotice = { context.getString(R.string.chat_draft_missing_attachments) },
    )
    private var restoredPendingConfiguration: ConversationDraftRepository.Configuration? = null
    private var modelCatalogGeneration = 0L


    init {
        viewModelScope.launch {
            displayedState.map { it.currentModel }.distinctUntilChanged().collectLatest { model ->
                val efforts = if (model == null || model.source != ModelInfo.ModelSource.Cloud) emptyList() else withContext(Dispatchers.IO) { reasoningEfforts(model) }
                displayedState.update { state -> if (state.currentModel == model) state.copy(availableReasoningEfforts = efforts) else state }
            }
        }
        viewModelScope.launch {
            memoryProfileDataStore.skillCatalog.catch { Log.w("ChatViewModel", "skillCatalog collector failed", it) }
                .collect { skills ->
                    val update: (ChatUiState) -> ChatUiState = { it.copy(uploadedSkills = skills) }
                    displayedState.update(update)
                    runRegistry.updateAllActiveStates(update)
                }
        }
        viewModelScope.launch {
            memoryProfileDataStore.profile.catch { Log.w("ChatViewModel", "profile collector failed", it) }.collect { profile ->
                val prev = memoryEditorSnapshot; val prevLt = prev?.longTermMemory?.joinToString("\n"); val prevPrefs = prev?.userPreferences?.joinToString("\n")
                memoryEditorSnapshot = profile
                val update: (ChatUiState) -> ChatUiState = { state ->
                    state.copy(
                        longTermMemory = if (prevLt != null && state.longTermMemory != prevLt) state.longTermMemory else profile.longTermMemory.joinToString("\n"),
                        userPreferences = if (prevPrefs != null && state.userPreferences != prevPrefs) state.userPreferences else profile.userPreferences.joinToString("\n"),
                        uploadedSkills = profile.uploadedSkills, uploadedDocuments = profile.uploadedDocuments, mcpServers = profile.mcpServers, customDataSources = profile.customDataSources,
                        dataSources = buildDataSources(profile.uploadedDocuments, state.hostUploadedDocuments, profile.mcpServers, state.hostMcpServers, profile.customDataSources),
                    )
                }
                displayedState.update(update)
                runRegistry.updateAllActiveStates(update)
            }
        }
        viewModelScope.launch {
            suspend fun runStartupStep(label: String, block: suspend () -> Unit) = runCancellable { block() }.onFailure { Log.w("ChatViewModel", "$label failed", it) }
            val initialLoad = conversationLoads.currentGeneration()
            runStartupStep("composerDrafts initialize") { composerDrafts.initialize() }
            val restored = runCatching { composerDrafts.pendingConfiguration() }.getOrNull()
            restoredPendingConfiguration = restored
            if (_uiState.value.conversationId == null && restored != null) _uiState.update {
                it.copy(currentModel = restored.model, currentParameters = restored.parameters, contextMaxTokens = restored.parameters.maxContextTokens, executionHostBinding = restored.hostBinding)
            }
            loadAvailableModels()
            refreshDefaults()
            runStartupStep("loadPreferences") { loadPreferences() }
            runStartupStep("loadConversations") {
                refreshDirectory(null, restoreLast = conversationLoads.isCurrent(initialLoad))
            }
        }
    }

    private var memoryEditorSnapshot: com.nola.domain.model.ChatMemoryProfile? = null
    private var documentEditorSnapshot: com.nola.data.local.datastore.MemoryProfileDataStore.DocumentEditorSnapshot? = null

    private fun loadPreferences() {
        viewModelScope.launch {
            prefs.hostDeviceGrants.catch { Log.w("ChatViewModel", "hostDeviceGrants collector failed", it) }.collect { g ->
                updateChat {
                    val source = continuity.ownerHostId(it.conversationId) ?: g.identity
                    it.copy(pairedHostIdentity = source, hybridDeviceToolsEnabled = source == g.identity && g.enabled,
                        hybridDeviceCapabilities = if (source == g.identity) g.capabilities else emptySet())
                }
            }
        }
        launchCancellable(onError = { Log.w("ChatViewModel", "loadPreferences failed", it) }) {
            val agentMode = prefs.isAgentModeEnabled.first()
            val documents = memoryProfileDataStore.documentEditor()
            val profile = chatRepo.getMemoryProfile().copy(uploadedDocuments = documents.documents)
            documentEditorSnapshot = documents; memoryEditorSnapshot = profile
            healthConnectionState = readHealthConnectionState()
            val dataSources = buildDataSources(profile.uploadedDocuments, mcpServers = profile.mcpServers, customDataSources = profile.customDataSources)
            updateChat {
                it.copy(
                    agentMode = agentMode,
                    longTermMemory = profile.longTermMemory.joinToString("\n"),
                    userPreferences = profile.userPreferences.joinToString("\n"), uploadedSkills = profile.uploadedSkills,
                    uploadedDocuments = profile.uploadedDocuments, mcpServers = profile.mcpServers, dataSources = dataSources, customDataSources = profile.customDataSources,
                )
            }
        }
    }

    /** Defaults for new chats. Settings can change them while a draft is open. */
    fun refreshDefaults() {
        launchCancellable(onError = { Log.w("ChatViewModel", "Defaults could not be read", it) }) {
            val (permission, autoCompact) = withContext(Dispatchers.IO) {
                val saved = prefs.takeSavedPermissionDefault()
                // The old value only covered new chats. Never widen the default for everything else with it.
                if (saved != null && saved != com.nola.core.AndroidAgentPermissionMode.AllowAll && applicationRuntime.defaultPermissionMode() == null)
                    applicationRuntime.saveDefaultPermissionMode(saved)
                (applicationRuntime.defaultPermissionMode() ?: com.nola.core.AndroidAgentPermissionMode.WorkspaceAuto) to
                    memoryProfileDataStore.autoCompactTriggerPercent.first()
            }
            defaultPermissionMode = permission
            updateChat { it.copy(autoCompactTriggerPercent = autoCompact,
                permissionMode = if (it.conversationId == null && !it.permissionBlocksSubmission) draftPermissionMode() else it.permissionMode) }
        }
    }

    private fun draftPermissionMode() = composerDrafts.pendingConfiguration()?.permissionMode ?: defaultPermissionMode

    fun loadAvailableModels() {
        val request = ++modelCatalogGeneration
        val owner = composerDrafts.captureRead(_uiState.value.conversationId, modelSelectionGeneration)
        launchCancellable(onError = { failure ->
            Log.w("ChatViewModel", "Model catalog read failed", failure)
            if (request == modelCatalogGeneration && composerDrafts.ownsRead(owner, _uiState.value.conversationId, modelSelectionGeneration)) {
                updateChat { it.copy(error = it.error ?: context.getString(R.string.model_connections_failed)) }
            }
        }) { refreshAvailableModels(request, owner) }
    }

    private suspend fun refreshAvailableModels(request: Long, owner: ConversationComposerDrafts.ReadOwner) {
        val models = modelRepo.listDirectModels().toMutableList()
        val host = prefs.webHostConfiguration()
        val savedHosts = prefs.listSavedWebHosts()
        if (host != null) {
            val activeProfile = savedHosts.firstOrNull { it.address == host.address && it.pin == host.pin && it.identity == host.identity }
            val hostLabel = activeProfile?.computerName
                ?: context.getString(R.string.models_web_host)
            models.add(ModelInfo("web-host", hostLabel, ModelInfo.ModelSource.WebHost))
        }
        val activeModel = models.firstOrNull { it.id == modelService.currentModelId && it.profileId == modelService.currentProfileId && it.source == modelService.currentModelSource.toModelSource() }
            ?: models.firstOrNull { it.source == ModelInfo.ModelSource.Local && modelService.currentProfileId == null && it.profileId == null && it.id == modelService.currentModelId }
            ?: defaultModel.current(models)
        val activeParameters = activeModel?.let { modelParamsStore.loadParameters(it.parameterProfileId) }
        val defaultHostBinding = if (activeModel?.source == ModelInfo.ModelSource.WebHost && host != null) com.nola.domain.model.ExecutionHostBinding(host.address, host.pin.takeIf(String::isNotBlank)) else null
        if (request != modelCatalogGeneration) return
        val visible = displayedState.value
        val previous = visible.executionHostBinding
        if (previous != null && composerDrafts.ownsRead(owner, visible.conversationId, modelSelectionGeneration) &&
            savedHosts.none { it.address == previous.baseURL && it.pin == previous.tlsCertificateSHA256.orEmpty() }) {
            clearRetiredHost(previous.baseURL, previous.tlsCertificateSHA256.orEmpty())
        }
        updateChat { state ->
            val applyDefault = state.conversationId == null && state.currentModel == null && composerDrafts.ownsRead(owner, null, modelSelectionGeneration)
            state.copy(
                availableModels = models, modelCatalogLoaded = true,
                currentModel = if (applyDefault) activeModel else state.currentModel,
                currentParameters = if (applyDefault) activeParameters ?: state.currentParameters else state.currentParameters,
                executionHostBinding = if (applyDefault) defaultHostBinding else state.executionHostBinding,
            )
        }
        val pendingState = _uiState.value
        if (pendingState.conversationId != null || !composerDrafts.ownsRead(owner, null, modelSelectionGeneration)) return
        if (composerDrafts.pendingConfiguration() == null) {
            composerDrafts.savePendingConfiguration(owner.key,
                ConversationDraftRepository.Configuration(pendingState.currentModel, pendingState.currentParameters, userConfigured = false, hostBinding = pendingState.executionHostBinding))
        }
        // A fresh or restored draft can inherit the paired computer without going through setModel().
        // Resolve only its own binding, and never overwrite a selection made during the async read.
        val binding = pendingState.executionHostBinding ?: return
        if (pendingState.currentModel?.source != ModelInfo.ModelSource.WebHost || host == null ||
            binding.baseURL != host.address || binding.tlsCertificateSHA256.orEmpty() != host.pin) return
        val configuration = buildHostConfig(host)
        val current = _uiState.value
        if (request != modelCatalogGeneration || current.conversationId != null || current.executionHostBinding != binding ||
            !composerDrafts.ownsRead(owner, null, modelSelectionGeneration)) return
        if (current.hostOnline == true && webAgentProvider.config == configuration) return
        webAgentProvider.config = configuration
        refreshHostAgentSettings(null, owner.selectionGeneration)
    }

    fun loadConversations() = refreshDirectory(null)

    private fun refreshDirectory(writeError: String?, restoreLast: Boolean = false) {
        val generation = ++directoryGeneration
        val restoreOwner = if (restoreLast && displayedState.value.conversationId == null && !composerDrafts.shouldRestorePending())
            composerDrafts.captureRead(null, modelSelectionGeneration) else null
        launchCancellable(onError = { if (generation == directoryGeneration) conversationListError.value = writeError ?: context.getString(R.string.conversation_refresh_failed) }) {
            val rows = withContext(Dispatchers.IO) { conversationRepo.getAllConversations().filter { it.agentRoomOwner == null } }
            if (generation != directoryGeneration) return@launchCancellable
            val previous = conversationCatalog.value.orEmpty().associateBy { it.id }
            val unmoved = prefs.localArchive()
            val current = rows.map { row ->
                val old = previous[row.id]
                if (row.executionHostBinding != null && old?.executionHostBinding == row.executionHostBinding) row.copy(shelf = old.shelf)
                else if (row.executionHostBinding != null && row.id in unmoved) row.copy(shelf = row.shelf.copy(archived = true)) else row
            }
            directory.value = current
            conversationListError.value = writeError
            // Select from the very same Core snapshot the directory displays.
            // A tap, a new draft or a model change during the read wins.
            if (restoreOwner != null && current.isNotEmpty() &&
                composerDrafts.ownsRead(restoreOwner, displayedState.value.conversationId, modelSelectionGeneration) &&
                !composerDrafts.shouldRestorePending()) {
                runCancellable { loadConversation(current.first().id) }
                    .onFailure { Log.w("ChatViewModel", "loadLastConversation failed", it) }
            }
            moveLocalArchiveToCore(current, current.filter { it.executionHostBinding == null }.mapTo(mutableSetOf()) { it.id })
            val active = prefs.pairedWebHost() ?: return@launchCancellable
            val remote = rows.filter { it.executionHostBinding?.let { b -> b.baseURL == active.address && b.tlsCertificateSHA256.orEmpty() == active.pin } == true }
            if (remote.isEmpty()) return@launchCancellable
            val config = resolveBoundHost(requireNotNull(remote.first().executionHostBinding))
            val remoteIds = withContext(Dispatchers.IO) {
                remote.associate { row ->
                    val ref = hostSessionReference(row.id)
                    row.id to when { ref == null -> row.id; ref["host"] != JsonPrimitive(config.expectedHostId) -> null; else -> ref.getValue("session").jsonPrimitive.content }
                }
            }
            val pins = runCancellable {
                com.nola.data.remote.api.AndroidHostReadGate.read(config.hostBaseUrl, retry = false) {
                    webAgentProvider.conversationPins(config).read(remoteIds.values.filterNotNull().distinct())
                }
            }.getOrNull() ?: return@launchCancellable
            if (prefs.pairedWebHost()?.identity != config.expectedHostId || generation != directoryGeneration) return@launchCancellable
            directory.update { list ->
                list?.map { row -> remoteIds[row.id]?.let(pins::get)?.let { row.copy(shelf = it.shelf.copy(idleSinceMs = it.shelf.idleSinceMs.takeIf { ms -> ms > 0 } ?: row.shelf.idleSinceMs)) } ?: row }
            }
            directory.value?.let { moveLocalArchiveToCore(it, remoteIds.filterValues { id -> id in pins }.keys) }
        }
    }

    fun renameConversation(conversationId: String, rawTitle: String) {
        val trimmed = rawTitle.trim()
        if (conversationId.isBlank() || trimmed.isEmpty()) return
        launchCancellable(onError = { error -> conversationListError.value = error.message ?: error.toString() }) {
            withContext(Dispatchers.IO) { conversationRepo.updateTitle(conversationId, trimmed) }
            directory.update { list ->
                list?.map { conv -> if (conv.id == conversationId) conv.copy(title = trimmed) else conv }
            }
            loadConversations()
        }
    }

    internal suspend fun loadEarlierHistory() {
        val state = displayedState.value
        val owner = state.conversationId ?: return
        val cursor = state.historyBeforeOrdinal ?: return
        val generation = conversationLoads.currentGeneration()
        fun current(now: ChatUiState) = now.conversationId == owner &&
            generation == conversationLoads.currentGeneration() &&
            now.historyBeforeOrdinal == cursor && now.historyEventSequence == state.historyEventSequence &&
            !now.processingState.isGenerating && now.compactionSourceStatus != CompactionSourceStatus.Loading
        if (!current(state)) return
        try {
            val (window, older) = withContext(Dispatchers.IO) {
                val page = conversationRepo.getProjectionWindow(owner, cursor)
                check(!page.hasMore || (page.beforeOrdinal ?: cursor) < cursor)
                page to CanonicalConversationProjector.project(page.projection)
            }
            if (!current(displayedState.value)) return
            if (window.eventSequence != state.historyEventSequence) {
                loadConversation(owner)
                return
            }
            displayedState.update { now ->
                if (!current(now)) now else now.copy(
                    messages = CompactionSourceNavigator.mergeFetchedOlderPages(listOf(older), now.messages),
                    historyBeforeOrdinal = window.beforeOrdinal,
                    hasMoreHistory = window.hasMore,
                )
            }
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            displayedState.update { now ->
                if (!current(now)) now else now.copy(error = context.getString(R.string.compaction_source_failed))
            }
        }
    }

    private class OpeningPresentation(
        val conversation: Conversation,
        val remoteBacked: Boolean,
        val tasks: AgentCoreTaskProjection?,
        val window: com.nola.domain.projection.ConversationProjectionWindowV1,
        val messages: List<ConversationMessage>,
        val trace: AgentTraceProjection,
        val privatePending: Result<com.nola.data.local.AndroidPendingExpertAdmission?>,
        val remotePending: RemoteExpertRetryIntent?,
        val expertParent: String?,
        val snapshot: com.nola.data.local.ConversationRuntimeSnapshot?,
        val parameters: ModelParameters?,
    )

    // Stay off Main between reads. Compose can animate the navigation while Core
    // prepares the transcript. The caller checks the load generation before applying it.
    private suspend fun prepareOpening(convId: String, mark: (String) -> Unit): OpeningPresentation? =
        withContext(Dispatchers.IO) {
            mark("Worker started")
            val header = conversationRepo.getConversation(convId) ?: return@withContext null
            mark("Header ready")
            val sourceOwner = applicationRuntime.conversationSourceOwner(convId)
            val local = sourceOwner == com.nola.data.local.ConversationSourceOwner.Local
            // Core resolves a Bot's model on every read. Only a Bot without one
            // uses this device's default, which is shown but never stored.
            val fallback = if (local && header.botId != null && header.executionHostBinding == null && header.executionBackend == "nola" &&
                header.selectedModelInfo == null && header.botModelOverride.isNullOrBlank()) {
                val models = modelRepo.listDirectModels()
                defaultModel.current(models) ?: models.firstOrNull()
            } else null
            val parameters = fallback?.let { modelSettings(it) }
                ?: header.selectedModelInfo?.let { conversationRepo.modelParameters(convId, it, modelSettings(it)) }
            val conv = fallback?.let {
                header.copy(selectedModelInfo = it, modelSelectionID = com.nola.data.repository.conversationModelIdentity(it))
            } ?: header
            val remoteBacked = conv.selectedModelInfo?.source == ModelInfo.ModelSource.WebHost ||
                (conv.executionHostBinding != null && sourceOwner is com.nola.data.local.ConversationSourceOwner.Remote)
            val trace = async { agentTraceRepository.latestProjection(convId) ?: AgentTraceProjection() }
            // A newly created conversation may not have a task checkpoint yet.
            val tasks = if (!local) null else runCatching {
                val read = applicationRuntime.executeQuery(buildJsonObject {
                    put("type", "load_conversation_task_projection_v1")
                    put("locale", java.util.Locale.getDefault().toLanguageTag())
                    put("conversation_id", convId)
                }).jsonObject
                decodeAgentCoreTaskProjection(read["task_projection"], read.getValue("core_session_id").jsonPrimitive.content)
            }.getOrNull()
            mark("Task projection ready")
            val window = conversationRepo.getProjectionWindow(convId, beforeOrdinal = null)
            mark("Window decoded")
            val messages = CanonicalConversationProjector.project(window.projection)
            mark("History prepared")
            val privatePending = runCatching {
                if (local) applicationRuntime.expertHostFactory.pendingAdmission(convId) else null
            }
            // An unpaired computer cannot hydrate remote actions, but local history is still readable.
            val remotePending = conv.executionHostBinding?.let { findBoundHost(it) }?.let { readRemoteExpertRetry(it, convId) }
            val expertParent = conv.agentRoomOwner?.let { owner ->
                val remoteKey = "remote_expert_context_source/v1/$convId"
                val key = if (conv.executionHostBinding != null) remoteKey else "agent_chat_room_conversation/${owner.roomId}"
                val record = applicationRuntime.executeQuery(buildJsonObject { put("type", "get_product_setting"); put("key", key) })
                if (record == JsonNull) null else Json.parseToJsonElement(record.jsonObject.getValue("value_json").jsonPrimitive.content).jsonObject.let { link ->
                    require(link["room_id"]?.jsonPrimitive?.content == owner.roomId)
                    if (conv.executionHostBinding != null) { require(link["conversation_id"]?.jsonPrimitive?.content == convId); link["parent_conversation_id"]?.jsonPrimitive?.content }
                    else link["conversation_id"]?.jsonPrimitive?.content
                }
            }
            val snapshot = runCatching { applicationRuntime.conversationRuntimeSnapshot(convId) }.getOrNull()
            OpeningPresentation(conv, remoteBacked, tasks, window, messages, trace.await(),
                privatePending, remotePending, expertParent, snapshot, parameters).also { mark("Worker finished") }
        }

    fun loadConversation(convId: String) = loadConversation(convId, background = false)
    /** Model limits, names and Bot settings can change on another screen while this chat stays open. */
    fun onModelsOrBotsChanged() {
        loadAvailableModels()
        val state = displayedState.value
        val id = state.conversationId ?: return
        if (state.processingState == ProcessingState.Idle && state.currentModel?.source != ModelInfo.ModelSource.WebHost) reloadConversationInBackground(id)
    }

    fun reloadConversationInBackground(convId: String) = loadConversation(convId, background = true, forceReload = true)

    // Keep the confirmation sheet up until Core has published this bookmark.
    // An old display with the same ID does not belong to a newly acquired lease.
    internal suspend fun acquireComputerConversation(
        source: ComputerDirectory, row: com.nola.data.remote.api.ComputerConversation,
    ): String {
        val id = continuity.acquire(source, row)
        var delivered = false
        try {
            loadConversation(id, background = false)
            check(conversationLoads.awaitDirectorySelection(id) && continuity.owns(id) &&
                displayedState.value.conversationId == id)
            loadConversations()
            delivered = true
            return id
        } finally {
            if (!delivered) continuity.leave(id)
        }
    }

    // The row can receive a tap while the initial directory selection is
    // already hydrating. Join it and navigate only after that owner commits.
    internal suspend fun openFromDirectory(convId: String): Boolean {
        // Connections already awaited the selected lease before navigating here.
        if (continuity.owns(convId) && displayedState.value.conversationId == convId &&
            conversationLoads.opening.value == null) return true
        if (conversationLoads.opening.value?.id != convId) {
            loadConversation(convId, background = false, fromDirectory = true)
        }
        if (!conversationLoads.awaitDirectorySelection(convId)) return false
        if (displayedState.value.conversationId == convId) return true
        if (conversationListError.value == null) {
            conversationListError.value = context.getString(R.string.chat_conversation_unavailable)
        }
        return false
    }

    // Timing only. Host credentials, conversation IDs, titles and message text must never be logged.
    private fun historyOpeningTrace(enabled: Boolean): (String) -> Unit {
        val measureOpening = enabled && android.util.Log.isLoggable("HistoryOpening", android.util.Log.DEBUG)
        val started = if (measureOpening) android.os.SystemClock.elapsedRealtime() else 0L
        return { stage ->
            if (measureOpening) android.util.Log.d("HistoryOpening", "$stage in ${android.os.SystemClock.elapsedRealtime() - started}ms")
        }
    }

    private fun loadConversation(
        convId: String, background: Boolean, reconcileNativeIntent: Boolean = false, fromDirectory: Boolean = false, forceReload: Boolean = false,
    ) {
        val markOpening = historyOpeningTrace(enabled = !background)
        if (!background) {
            continuity.currentOwner.value?.takeIf { it != convId }?.let(continuity::leave)
            runRegistry.find(composerDrafts.ownerKey(displayedState.value.conversationId))?.let { it.v2DeltaCoalescer.flush(it.state) }
            composerDrafts.flushPendingDebounces()
            modelSelectionGeneration += 1
            if (_uiState.value.conversationId != convId) {
                displayedState.value.conversationId?.let { previous ->
                    if (previous != convId) localGoalWakes.remove(previous)?.cancel()
                }
                selectedConversationAgentIds.value = emptySet(); selectedConversationAgentRevisions.clear(); selectedConversationAgentParticipants.clear()
                expertPickerSource = null; expertRejoinRequest.value = null; expertRejoinError.value = null
            }
        }
        val loadGeneration = if (background) conversationLoads.currentGeneration() else conversationLoads.beginRequest()
        val openingHandoff = !background && continuity.owns(convId)
        runRegistry.find(composerDrafts.ownerKey(convId))?.takeIf {
            !openingHandoff && !reconcileNativeIntent && !forceReload && it.retainsLoadedPresentation()
        }?.let { session ->
            if (!background) {
                session.v2DeltaCoalescer.flush(session.state)
                val restored = session.state.value
                session.state.value = restored.copy(unknownEffectRecovery = restored.unknownEffectRecovery?.copy(loadGeneration = loadGeneration))
                displayedState.value = session.state.value
                syncDisplayedStreamingState(session.state.value)
            }
            runRegistry.scope(session).launch { runCatching { refreshPermissionOwnerProjection(session) } }
            return
        }
        // Reacquiring the same bookmark is a new Host binding too. Its
        // previous session remains selected while Core reads the local window.
        if (!background && (displayedState.value.conversationId != convId || openingHandoff)) {
            conversationLoads.trackOpening(viewModelScope, loadGeneration, convId)
        }
        val seededBackgroundState = if (displayedState.value.conversationId == convId) {
            displayedState.value
        } else {
            ChatUiState(conversationId = convId, processingState = ProcessingState.BuildingContext)
        }
        val loadingSession = if (background) runRegistry.session(composerDrafts.ownerKey(convId),
            seededBackgroundState).also { it.loadingPresentation = true } else null
        (loadingSession?.let(runRegistry::scope) ?: viewModelScope).launch {
            var published = false
            try {
                fun canCommitLoad() = isExecutionCurrent(loadGeneration) && (!openingHandoff || continuity.owns(convId))
                val prepared = prepareOpening(convId, markOpening)
                if (!canCommitLoad()) return@launch
                if (prepared == null) {
                    if (openingHandoff) return@launch
                    if (fromDirectory) conversationListError.value = context.getString(R.string.chat_conversation_unavailable)
                    else markConversationUnavailable()
                    return@launch
                }
                val conv = prepared.conversation; val remoteBacked = prepared.remoteBacked; val localTasks = prepared.tasks
                // Settings and deep links can open a session created outside this
                // ViewModel. Show the same Core header before the first frame.
                if (!background && conv.agentRoomOwner == null && directory.value.orEmpty().none { it.id == conv.id }) {
                    directory.update { list -> listOf(conv) + list.orEmpty() }
                    refreshDirectory(null)
                }
                val window = prepared.window; val messages = prepared.messages
                prepared.remotePending?.let { saved ->
                    pendingExpertAdmissionByDraft.restore(composerDrafts.ownerKey(convId), saved.input)
                    selectedConversationAgentIds.value = saved.input.selectedParticipants.map { it.agentId }.toSet()
                    saved.input.selectedParticipants.forEach { ref ->
                        selectedConversationAgentRevisions[ref.agentId] = ref.agentRevision
                        selectedConversationAgentParticipants[ref.agentId] = com.nola.data.repository.RoomParticipant(
                            ref.participantId, ref.agentId, ref.agentRevision, context.getString(R.string.chat_experts), ref.contextConversationId, true, "",
                        )
                    }
                }
                val nativePending = prepared.privatePending.getOrNull()?.also { pendingExpertAdmissionByDraft.restore(composerDrafts.ownerKey(convId), it.input) }
                val childOwner = window.projection.taskChildOwner
                val restoredLiveMessage = messages.lastOrNull { it.meta?.get(CONVERSATION_SURFACE_LIVE_META_KEY) == "true" }
                val restoredThinking = restoredLiveMessage?.let { decodeAgentThinkingFromMeta(it.meta) }.orEmpty()
                val restoredToolEvents = restoredLiveMessage?.let { decodeHostToolEventsFromMeta(it.meta) }.orEmpty()
                val runtimeSnapshot = prepared.snapshot.takeUnless { remoteBacked }
                val selectedModel = conv.selectedModelInfo
                val control = runtimeSnapshot?.control
                val params = applyRuntimeReasoningEffort(prepared.parameters ?: ModelParameters(), control?.reasoningEffort, selectedModel?.let(::reasoningEfforts).orEmpty())
                val hydratedPermissionMode = runCatching { conversationPermissionMode(control?.permissionProfile ?: conv.permissionMode, defaultPermissionMode) }
                    .getOrElse { conversationPermissionMode(conv.permissionMode, defaultPermissionMode) }
                val generationOverride = selectedModel?.let { com.nola.domain.model.ConversationGenerationOverride.modelKeyOrNull(it)?.let(conv.generationOverrides::get) }
                    ?: com.nola.domain.model.ConversationGenerationOverride()
                if (!canCommitLoad()) return@launch
                markOpening("Ready to publish")
                _uiState.update {
                    val liveProcessingState = when {
                        !remoteBacked && window.projection.activeRun != null -> ProcessingState.AwaitingRecovery
                        restoredLiveMessage == null -> ProcessingState.Idle
                        restoredLiveMessage.text.isNotEmpty() -> ProcessingState.Streaming
                        restoredThinking.isNotEmpty() -> ProcessingState.ParsingThinking
                        else -> ProcessingState.BuildingContext
                    }
                    val base = if (it.conversationId == convId) it else it.newConversationPresentation(defaultPermissionMode)
                    // The computer keeps the text of its chats. What was read before stays on the
                    // page until the computer answers. A chat taken over again starts from its answer.
                    val keepsShown = remoteBacked && messages.isEmpty() && base.messages.isNotEmpty() &&
                        base.executionHostBinding == conv.executionHostBinding && !continuity.owns(convId)
                    base.copy(
                        conversationId = convId, coreTaskProjection = localTasks ?: AgentCoreTaskProjection(), taskChildOwner = childOwner,
                        expertContextOwner = conv.agentRoomOwner, expertContextParentId = prepared.expertParent,
                        agentPermissionRequest = null, agentPermissionAction = null, unknownEffectRecovery = null, resolvingUnknownEffects = false,
                        messages = if (keepsShown) base.messages else messages,
                        historyBeforeOrdinal = window.beforeOrdinal, historyEventSequence = window.eventSequence, hasMoreHistory = window.hasMore,
                        compactionSourceTargetId = null, compactionSourceStatus = CompactionSourceStatus.Idle,
                        activeTurnId = window.projection.activeRun?.runId, journalResponse = restoredLiveMessage,
                        activeResponseId = restoredLiveMessage?.id, activeResponseStartedAt = restoredLiveMessage?.createdAt,
                        currentResponse = restoredLiveMessage?.text.orEmpty(), thinking = restoredThinking, thinkingFinished = false,
                        replyProgress = null,
                        queuedMessages = emptyList(), queueErrorRes = null,
                        toolEvents = restoredToolEvents.distinctBy { e -> e.id }, hostPermissionQueue = emptyList(),
                        processingState = if (restoredLiveMessage == null && (nativePending != null || prepared.privatePending.isFailure)) ProcessingState.AwaitingRecovery else liveProcessingState,
                        pendingExpertHostAdmission = nativePending,
                        expertHostConfirmationStatus = if (nativePending != null || prepared.privatePending.isFailure) context.getString(R.string.expert_host_awaiting_confirmation) else null,
                        checkingExpertHostAdmission = false, currentExecutionBackend = conv.executionBackend, currentModel = selectedModel,
                        configurationRevision = conv.configurationRevision, pendingCommandId = null, executionHostBinding = conv.executionHostBinding,
                        // Reacquiring the same bookmark still needs a fresh Host snapshot. Its
                        // previous remote session ID does not confirm that the chat is empty.
                        v2SessionId = if (remoteBacked && continuity.owns(convId)) null else base.v2SessionId,
                        error = if (!remoteBacked && conv.botId != null && conv.botModelOverride != null && selectedModel == null)
                            com.nola.ui.components.BotEditorStrings(context)("missingModel")
                            else if (!remoteBacked && conv.modelSelectionID != null && selectedModel == null)
                                context.getString(R.string.chat_model_unavailable) else null,
                        sessionMemory = conv.sessionMemory, knowledgePoints = conv.knowledgePoints, conversationWiki = conv.wiki,
                        selectedDataSourceIds = conv.dataSourceIds, contextUsageDetail = null, currentParameters = params,
                        generationOverride = generationOverride, responseStyleOverride = conv.promptResponseStyle, planMode = control?.planMode ?: false,
                        activeHostModelOverride = null, permissionMode = hydratedPermissionMode, permissionSaving = false, permissionSaveFailed = false,
                        permissionPolicyRunId = null, permissionPolicyRevision = 0, remotePermissionPolicy = null, remotePermissionApplicationState = null,
                        traceProjection = prepared.trace,
                    ).applyCanonicalContextUsage(window.projection.contextUsage)
                        .let { hydrated -> if (runtimeSnapshot != null) reconcileRuntimeSnapshot(hydrated, convId, runtimeSnapshot) else hydrated }
                }
                published = true
                if (!background && !openingHandoff) conversationLoads.finishOpening(loadGeneration)
                if (childOwner != null) return@launch
                val pendingRun = window.projection.activeRun
                val pendingCommand = withContext(Dispatchers.IO) { applicationRuntime.pendingConversationCommand(convId) }
                if (!canCommitLoad() || _uiState.value.conversationId != convId) return@launch
                if (pendingCommand != null) _uiState.update {
                    it.copy(processingState = ProcessingState.AwaitingRecovery, pendingCommandId = pendingCommand,
                        error = com.nola.data.local.AndroidApplicationRuntime.PendingMutation(pendingCommand).message)
                }
                val permissionOwnerSession = executionSession
                if (runRegistry.current == null) permissionOwnerSession.state.value = displayedState.value
                permissionOwnerSession.permissionSourceUnconfirmed = remoteBacked
                if (!permissionOwnerSession.permissionSourceUnconfirmed) runCatching { refreshPermissionOwnerProjection(permissionOwnerSession) }
                val recoveryInspected = if (pendingRun != null && !remoteBacked) refreshUnknownEffectRecovery(conv, pendingRun.runId, loadGeneration) else false
                if (!isExecutionCurrent(loadGeneration) || _uiState.value.conversationId != convId) return@launch
                if (!remoteBacked && shouldResumeLoadedDeviceRun(pendingRun?.state, recoveryInspected, pendingCommand != null, _uiState.value.unknownEffectRecovery != null)) {
                    val runId = checkNotNull(pendingRun).runId
                    val detached = withContext(Dispatchers.IO) { agentTurnService.hasDetachedModelDelivery(runId) }
                    if (!isExecutionCurrent(loadGeneration) || _uiState.value.conversationId != convId) return@launch
                    if (!detached) resumeExistingDeviceRun(conversation = conv, runId = runId)
                } else if (!remoteBacked && pendingRun != null) {
                    _uiState.update { it.copy(processingState = ProcessingState.AwaitingRecovery) }
                }
                if (pendingRun == null && !remoteBacked) {
                    val lastAssistant = window.projection.messages.lastOrNull { it.role == com.nola.domain.projection.ConversationProjectionV1.Role.Assistant }
                    val identity = window.assistantJournalHeads.mapNotNull { it["identity"] as? JsonObject }.singleOrNull {
                        it["conversation_id"] == JsonPrimitive(convId) && it["assistant_message_id"] == lastAssistant?.messageId?.let(::JsonPrimitive)
                    }
                    val sealed = identity?.let { captured -> withContext(Dispatchers.IO) { com.nola.core.loadAndroidHistoryTerminal(captured, applicationRuntime::executeQuery) } }
                    if (isExecutionCurrent(loadGeneration) && _uiState.value.conversationId == convId) presentSealedRunResult(convId, sealed?.result)
                    if (sealed == null || sealed.result["value"]?.jsonObject?.get("kind") in setOf(JsonPrimitive("answered"), JsonPrimitive("action_completed"))) {
                        wakeLocalGoal(convId); wakeIdleQueuedUiInput(convId)
                    }
                }
                if (remoteBacked) {
                    fun currentWindow() = _uiState.value.conversationId == convId && isExecutionCurrent(loadGeneration)
                    _uiState.update { if (currentWindow()) it.copy(processingState = ProcessingState.BuildingContext) else it }
                    try {
                        val configuration = resolveBoundHost(requireNotNull(conv.executionHostBinding)).let { c -> conv.agentRoomOwner?.let { c.copy(clientId = "room:${it.roomId}") } ?: c }
                        if (currentWindow()) {
                            remoteObservationConfiguration = configuration; webAgentProvider.config = configuration
                            remoteObservationInitialKey = null; remoteObservationVisibleHeads = window.assistantJournalHeads
                            _uiState.update { if (currentWindow()) it.copy(processingState = ProcessingState.BuildingContext) else it }
                            val session = executionSession
                            session.directHostHistory = conv.agentRoomOwner == null && window.assistantJournalHeads.isEmpty() &&
                                withContext(Dispatchers.IO) { conversationRepo.readRemoteSubmissionIntent(convId) } == null
                            if (!currentWindow()) return@launch
                            startRemoteConversationObservation(convId)
                            observeRemoteAgentTasks(convId)
                            val hostSettingsGeneration = modelSelectionGeneration
                            viewModelScope.launch { refreshHostAgentSettings(convId, hostSettingsGeneration) }
                            viewModelScope.launch {
                                fun sameOwner() = currentWindow() && !session.retired && session.configuration === configuration
                                if (!sameOwner()) return@launch
                                val initial = session.state.value
                                val sessionId = initial.v2SessionId?.takeIf { it.isNotBlank() }
                                val remoteSnapshot = runCancellable {
                                    withContext(Dispatchers.IO) {
                                        val remoteId = sessionId ?: readHostSession(configuration.expectedHostId, convId) ?: convId
                                        webAgentProvider.getConversationRuntimeSnapshot(remoteId, configuration)
                                    }
                                }.getOrElse {
                                    session.state.update { state ->
                                        if (sameOwner() && state.queuedMessages == initial.queuedMessages)
                                            state.copy(queueErrorRes = R.string.chat_queue_error) else state
                                    }
                                    return@launch
                                }
                                if (!sameOwner()) return@launch
                                val remoteCtrl = remoteSnapshot.control
                                val remotePerm = AndroidAgentPermissionMode.entries.firstOrNull { it.wireValue == remoteCtrl.permissionProfile }
                                val remoteModelOverride = remoteCtrl.modelOverride?.trim()?.takeIf { it.isNotEmpty() }
                                session.state.update { state ->
                                    if (!sameOwner()) return@update state
                                    val controls = state.copy(
                                        planMode = remoteCtrl.planMode, activeHostModelOverride = remoteModelOverride,
                                        permissionMode = if (state.permissionBlocksSubmission) state.permissionMode else remotePerm ?: state.permissionMode,
                                        currentParameters = applyRuntimeReasoningEffort(state.currentParameters, remoteCtrl.reasoningEffort, state.availableReasoningEfforts),
                                    )
                                    // Direct Host progress and history are fetched together. A
                                    // slower opening snapshot must not reopen a finished Run,
                                    // overwrite a newer queue, or resurrect its approvals.
                                    if (session.directHostHistory || !state.processingState.isGenerating ||
                                        state.activeTurnId != remoteSnapshot.activeRunId) {
                                        if (state.queuedMessages == initial.queuedMessages)
                                            controls.copy(queuedMessages = remoteSnapshot.queuedMessages) else controls
                                    } else reconcileRuntimeSnapshot(controls, convId, remoteSnapshot)
                                }
                            }
                        }
                    } catch (c: kotlinx.coroutines.CancellationException) { throw c }
                    catch (failure: Exception) {
                        Log.w("ChatViewModel", "Visible journal refresh unavailable")
                        if (currentWindow()) _uiState.update { it.copy(processingState = ProcessingState.Error, error = failure.message ?: context.getString(R.string.chat_agent_error)) }
                    }
                }
                if (!executionSession.directHostHistory) loadConversationExpertReplies(convId)
            } catch (c: kotlinx.coroutines.CancellationException) { throw c }
            catch (failure: Exception) {
                // Before publication, _uiState still belongs to the previous chat.
                // The picker reports a failed handoff and offers a fresh selection.
                if (!isExecutionCurrent(loadGeneration) || (openingHandoff && !published)) return@launch
                if (fromDirectory && displayedState.value.conversationId != convId) {
                    conversationListError.value = failure.message ?: context.getString(R.string.chat_conversation_unavailable)
                    return@launch
                }
                _uiState.update {
                    it.copy(
                        processingState = if (failure is com.nola.data.local.AndroidApplicationRuntime.PendingMutation) ProcessingState.AwaitingRecovery else ProcessingState.Error,
                        error = failure.message ?: context.getString(R.string.chat_agent_error),
                        pendingCommandId = (failure as? com.nola.data.local.AndroidApplicationRuntime.PendingMutation)?.requestId,
                    )
                }
            } finally {
                if (!background && isExecutionCurrent(loadGeneration)) {
                    if (!published || displayedState.value.conversationId != convId) continuity.leave(convId)
                    conversationLoads.finishOpening(loadGeneration)
                }
                loadingSession?.loadingPresentation = false
            }
        }
    }

    private var backgroundedAtMs: Long = 0L

    fun onConversationForeground() {
        remoteUiForeground = true
        val elapsedBgMs = if (backgroundedAtMs > 0L) (System.nanoTime() / 1_000_000L) - backgroundedAtMs else 0L
        backgroundedAtMs = 0L
        _uiState.value.conversationId?.let { wakeLocalGoal(it) }
        if (turnRuntime.hasActiveGeneration()) {
            // If Android Doze or Wi-Fi/5G handoff left the SSE TCP socket silently half-open
            // while backgrounded, kick off remote observation so sealed runs recover immediately
            // instead of waiting for the 5-minute socket timeout.
            if (elapsedBgMs >= 5_000L && _uiState.value.currentModel?.source == ModelInfo.ModelSource.WebHost) {
                _uiState.value.conversationId?.let { conversationId ->
                    startRemoteConversationObservation(conversationId)
                }
            }
            return
        }
        _uiState.value.conversationId?.let { conversationId ->
            if (_uiState.value.currentModel?.source == ModelInfo.ModelSource.WebHost) {
                // The explicit open starts observation once its Host binding is
                // ready. ON_RESUME may run first as the lock shield disappears.
                if (conversationLoads.opening.value?.id == conversationId && continuity.owns(conversationId)) return
                if (executionSession.configuration == null &&
                    _uiState.value.processingState == ProcessingState.AwaitingRecovery) {
                    loadConversation(conversationId)
                } else {
                    startRemoteConversationObservation(conversationId)
                    wakeRemoteUiQueue(conversationId)
                    val hostSettingsGeneration = modelSelectionGeneration
                    viewModelScope.launch {
                        refreshHostAgentSettings(conversationId, hostSettingsGeneration)
                    }
                }
            } else {
                if (_uiState.value.executionHostBinding == null &&
                    conversationCatalog.value?.firstOrNull { it.id == conversationId }?.botId != null) {
                    loadConversation(conversationId, background = true)
                }
                viewModelScope.launch {
                    try { wakeIdleQueuedUiInput(conversationId) }
                    catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                    catch (failure: Exception) {
                        if (_uiState.value.conversationId == conversationId) updateChat { it.copy(error = failure.message) }
                    }
                }
            }
        }
    }

    fun onConversationBackground() {
        backgroundedAtMs = System.nanoTime() / 1_000_000L
        composerDrafts.flushPendingDebounces()
        remoteUiForeground = false
        pauseLocalGoalsForLifecycle()
        remoteUiWakeJob?.cancel()
        // Backgrounding changes presentation only. Original dispatch/receipt
        // reconciliation stays with its owner, including unknown ACK windows.
    }

    private suspend fun hostSessionReference(localId: String): JsonObject? = withContext(Dispatchers.IO) {
        applicationRuntime.productSetting(hostSessionKey(localId))?.let { Json.parseToJsonElement(it.valueJson).jsonObject }
    }

    private suspend fun readHostSession(hostId: String, localId: String): String? =
        hostSessionId(hostId, hostSessionReference(localId))

    private fun hostSessionId(hostId: String, reference: JsonObject?): String? = reference?.let {
        require(it["host"] == JsonPrimitive(hostId)) { context.getString(R.string.chat_error_host_identity_changed) }
        it.getValue("session").jsonPrimitive.content
    }

    private suspend fun rememberHostSession(hostId: String, localId: String, remoteId: String,
        messages: List<ConversationMessage> = emptyList(),
        bound: RemoteSubmissionIntent? = null, handoff: Boolean = false) = withContext(Dispatchers.IO) {
        require(remoteId.isNotBlank())
        val previous = hostSessionReference(localId)
        val sameMapping = previous != null &&
            previous["host"] == JsonPrimitive(hostId) &&
            previous["session"] == JsonPrimitive(remoteId)
        val borrowed = handoff || sameMapping && previous?.get("handoff") == JsonPrimitive(true)
        val preview = if (borrowed) null else messages.lastOrNull { it.text.isNotBlank() }?.text?.replace("\n", " ")?.take(240)
        val reference = buildJsonObject {
            put("host", hostId)
            put("session", remoteId)
            if (borrowed) put("handoff", true)
            if (bound != null) {
                require(bound.identity.sourceHostId == hostId && bound.identity.conversationId == remoteId)
                put("bound_submission", buildJsonObject {
                    put("phase", "bound")
                    put("identity", bound.identity.wire())
                    put("request_digest", checkNotNull(bound.requestDigest))
                })
            } else if (sameMapping) {
                previous["bound_submission"]?.let { put("bound_submission", it) }
            }
            (preview ?: previous?.takeIf { sameMapping && !borrowed }?.get("preview")?.jsonPrimitive?.contentOrNull)?.let { put("preview", it) }
        }
        if (previous != reference) {
            applicationRuntime.putProductSetting(hostSessionKey(localId), reference.toString(), System.currentTimeMillis())
            if (preview != null) conversationPreviews.update { it + (localId to ConversationPreview(preview)) }
        }
        if (borrowed) {
            conversationPreviews.update { previews ->
                if (previews[localId]?.bookmarkHostId == hostId) previews
                else previews + (localId to ConversationPreview(bookmarkHostId = hostId))
            }
            return@withContext
        }
        val first = messages.firstOrNull { it.role == ChatRole.user }
        if (first != null && applicationRuntime.updateFirstMessageTitle(localId, first.id, first.text.trim().take(80), verifiedHostHistory = true)) {
            loadConversations()
        }
    }

    private suspend fun observePairedRun(
        configuration: WebAgentProvider.Config, identity: RemoteSubmissionIdentity,
    ): RemoteRunObservation {
        val key = com.nola.data.remote.api.RemoteRunKey(identity.conversationId, identity.submissionId, identity.assistantMessageId)
        val query = com.nola.data.remote.api.remoteObservationRequest(identity.sourceHostId, identity.clientId, identity.conversationId, key)
        return checkNotNull(com.nola.data.remote.api.decodeRemoteRunObservation(
            webAgentProvider.observationTransport(configuration)(query), identity.sourceHostId, identity.clientId, identity.conversationId, key))
    }

    private val RemoteRunObservation.sealKind: String?
        get() = terminalSeal?.get("result")?.jsonObject?.get("value")?.jsonObject?.get("kind")?.jsonPrimitive?.content

    /** [afterReply]: a reply of this page has just ended, and the computer may go on with the queue. */
    private fun observeDirectHostHistory(
        localId: String, configuration: WebAgentProvider.Config, afterSend: Boolean = false, afterReply: Boolean = false,
    ) {
        val session = executionSession
        val markOpening = historyOpeningTrace(enabled = !afterSend)
        if (session.directHistoryJob?.isActive == true || session.runtime.hasOutstandingGeneration()) return
        val sentIdentity = session.directPrepared?.identity.takeIf { afterSend }
        session.directHistoryJob = executionScope.launch {
            var borrowed = false
            fun current() = isActive && !session.retired && _uiState.value.conversationId == localId &&
                remoteObservationConfiguration === configuration && !session.runtime.hasOutstandingGeneration() &&
                (!borrowed || continuity.ownerHostId(localId) == configuration.expectedHostId)
            try {
                // Returning to the directory can resume this ViewModel after handback.
                // Read the mapping, lease requirement and receipt from one Core revision.
                val reference = hostSessionReference(localId)
                val saved = hostSessionId(configuration.expectedHostId, reference)
                borrowed = reference?.get("handoff") == JsonPrimitive(true)
                if (!current()) {
                    markOpening("Host observation skipped")
                    return@launch
                }
                markOpening("Host bookmark lookup")
                val knownId = saved ?: _uiState.value.v2SessionId
                session.directHistoryMissing = knownId == null
                val remoteId = knownId ?: localId
                val bound = withContext(Dispatchers.IO) {
                    (reference?.get("bound_submission") as? JsonObject)?.let {
                        com.nola.data.remote.api.decodeRemoteSubmissionIntent(it)
                    }
                }
                val identity = bound?.identity
                if (identity != null) {
                    require(identity.sourceHostId == configuration.expectedHostId && identity.clientId == configuration.clientId &&
                        identity.conversationId == remoteId)
                    session.directPrepared = bound
                }
                var checkExists = !afterReply
                var queue = _uiState.value.queuedMessages
                // Another reply came after the one that this phone asked for. Its receipt says nothing more.
                var superseded = afterReply
                var mayAdvance = sentIdentity != null && identity == sentIdentity
                // The running reply on the screen. While it goes on, only its own changes are read.
                var shown: com.nola.data.remote.api.WebHostChatHistory? = null
                while (current()) {
                    var sealKind: String? = null
                    var observedProgress: ReplyProgress? = null
                    if (bound != null && identity != null && shown == null && !superseded) {
                        val digest = checkNotNull(bound.requestDigest)
                        val result = webAgentProvider.submissionTransport(configuration)(
                            remoteSubmissionReconciliationRequest(identity, digest)).getValue("result").jsonObject
                        val receipt = decodeRemoteSubmissionReceipt(result, identity, digest)
                        if (!current()) return@launch
                        if (receipt.phase == RemoteSubmissionPhase.Prepared) {
                            _uiState.update { it.copy(activeResponseId = identity.assistantMessageId,
                                processingState = ProcessingState.AwaitingRecovery, error = context.getString(R.string.chat_awaiting_recovery)) }
                            return@launch
                        }
                        if (receipt.phase == RemoteSubmissionPhase.Admitted) {
                            session.receipt = receipt
                            session.admitted = true
                            retireSubmittedDraft()
                            val observation = observePairedRun(configuration, identity)
                            if (!current()) return@launch
                            observedProgress = observation.replyProgress
                            sealKind = observation.sealKind
                            if (observation.terminalSeal != null && !observation.canSubmit) mayAdvance = false
                            if (observation.recovery == com.nola.data.remote.api.RemoteRunRecovery.Inconsistent) {
                                _uiState.update { it.copy(activeResponseId = identity.assistantMessageId,
                                    processingState = ProcessingState.AwaitingRecovery, error = context.getString(R.string.chat_awaiting_recovery)) }
                                return@launch
                            }
                            if (observation.terminalSeal == null) sealKind = "pending"
                        }
                    }
                    if (!current()) return@launch
                    if (checkExists) markOpening("Host transcript requested")
                    val snapshot = webAgentProvider.v2ChatHistory(localId, remoteId, configuration, checkExists, shown)
                    if (checkExists) markOpening("Host transcript received")
                    if (!current()) return@launch
                    if (snapshot == null) {
                        // Earlier builds kept the direct Host session ID in memory only.
                        // A transcript from another session must never be attached by title.
                        session.directHistoryMissing = true
                        _uiState.update { it.copy(processingState = ProcessingState.Error,
                            error = context.getString(R.string.chat_missing_host_history)) }
                        return@launch
                    }
                    if (shown != null && (!snapshot.active || snapshot.runId != shown.runId)) {
                        // It ended. Read its receipt and the stored reply together.
                        shown = null
                        continue
                    }
                    if (snapshot.active && snapshot.runId != null && snapshot.runId != identity?.submissionId) {
                        superseded = true
                        mayAdvance = false
                        sealKind = null
                    }
                    val active = snapshot.active || sealKind == "pending"
                    val shownQueue = _uiState.value.queuedMessages
                    if (shown == null) {
                        val next = queue.firstOrNull()?.takeIf { it.hostSend }?.id
                        queue = runCancellable {
                            webAgentProvider.getConversationRuntimeSnapshot(remoteId, configuration).queuedMessages
                        }.getOrNull() ?: shownQueue
                        if (!current()) return@launch
                        // It went right between the two reads. Read again, so that it is never out of sight.
                        if (!active && next != null && queue.none { it.id == next }) continue
                    }
                    fun ChatUiState.currentQueue() = if (queuedMessages == shownQueue) queue else queuedMessages
                    if (!active && !checkExists && queue.firstOrNull()?.hostSend == true) {
                        // Right between two replies the page stays as it is.
                        _uiState.update { it.copy(processingState = ProcessingState.BuildingContext, queuedMessages = it.currentQueue()) }
                        delay(120)
                        continue
                    }
                    if (!active && sealKind != null) session.v2TurnCompleted = true
                    if (!active || saved == null && checkExists) {
                        rememberHostSession(configuration.expectedHostId, localId, remoteId, snapshot.messages)
                    }
                    if (!current()) return@launch
                    val firstPage = checkExists
                    checkExists = false
                    session.directHistoryMissing = false
                    session.permissionSourceUnconfirmed = false
                    // A card that still waits stays as it is, with an answer that is on its way.
                    val asked = snapshot.pending.mapNotNullTo(HashSet()) { event ->
                        (event as? SseEvent.V2PermissionRequested)?.requestId ?: (event as? SseEvent.V2UserQuestion)?.requestId
                    }
                    permissionSession.setHostRequests(permissionSession.hostRequests().filter { it.id in asked })
                    _uiState.update { state ->
                        val failedBySeal = sealKind in setOf("failed", "blocked", "incomplete")
                        val nextReply = superseded && snapshot.active && snapshot.runId != state.activeTurnId
                        val hadStreamError = !nextReply && !state.error.isNullOrBlank()
                        val hasTrailingAssistantText = snapshot.messages.lastOrNull()?.let { last ->
                            last.role == ChatRole.assistant && last.text.isNotBlank()
                        } == true
                        val preserveUnpersistedResponse = !active && !failedBySeal && !hadStreamError &&
                            state.currentResponse.isNotBlank() && !hasTrailingAssistantText
                        val preservePartials = active || failedBySeal || hadStreamError || preserveUnpersistedResponse
                        // A handoff can attach after the computer has already started a turn.
                        // The progress response contains full replacements, including empty resets.
                        val live = snapshot.takeIf { it.active && it.runId != null }
                        val nextProcessingState = when {
                            active -> ProcessingState.Streaming
                            failedBySeal || hadStreamError -> ProcessingState.Error
                            else -> ProcessingState.Idle
                        }
                        val nextError = when {
                            failedBySeal -> state.error ?: context.getString(R.string.chat_run_blocked)
                            hadStreamError -> state.error
                            else -> null
                        }
                        state.copy(
                            v2SessionId = remoteId,
                            messages = snapshot.messages,
                            queuedMessages = state.currentQueue(),
                            currentExecutionBackend = snapshot.executionBackend?.takeIf { continuity.owns(localId) }
                                ?: state.currentExecutionBackend,
                            v2UiSurfaces = snapshot.surfaces,
                            planMode = snapshot.planMode ?: state.planMode,
                            processingState = nextProcessingState,
                            activeTurnId = if (active) snapshot.runId ?: identity?.submissionId else null,
                            activeResponseId = if (active) snapshot.runId?.let { run ->
                                identity?.takeIf { it.submissionId == run }?.assistantMessageId ?: "$run:assistant"
                            } ?: identity?.assistantMessageId ?: state.activeResponseId else null,
                            activeResponseStartedAt = if (preservePartials) state.activeResponseStartedAt else null,
                            currentResponse = live?.liveText ?: if (preservePartials) state.currentResponse else "",
                            thinking = live?.liveReasoning ?: if (preservePartials) state.thinking else "",
                            replyProgress = live?.let { frame ->
                                frame.replyProgress ?: observedProgress?.takeIf { frame.runId == identity?.submissionId }
                            },
                            thinkingFinished = if (preservePartials) state.thinkingFinished else true,
                            toolEvents = live?.liveTools ?: if (preservePartials) state.toolEvents else emptyList(),
                            userQuestionQueue = state.userQuestionQueue.filter { it.requestId in asked },
                            submittingUserQuestionId = state.submittingUserQuestionId?.takeIf { it in asked },
                            hostPermissionQueue = state.hostPermissionQueue.filter { it.id in asked },
                            error = nextError,
                        )
                    }
                    if (firstPage) markOpening("Host transcript published count=${snapshot.messages.size}")
                    if (!active) {
                        refreshPermissionOwnerProjection(session)
                        if (mayAdvance && sealKind in setOf("answered", "action_completed")) advanceQueuedAfterSuccess(session)
                        return@launch
                    }
                    snapshot.pending.forEach { handleAgentEvent(it, localId) }
                    shown = snapshot.takeIf { it.active && it.follow != null && it.runId != null }
                    if (shown == null) delay(1_000)
                }
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                markOpening("Host read cancelled")
                throw cancelled
            } catch (failure: Exception) {
                markOpening("Host read failed ${failure.javaClass.simpleName}")
                if (current()) {
                    val reason = hostFailureText(failure)
                    _uiState.update { state -> state.copy(
                        processingState = if (session.directPrepared != null && !session.v2TurnCompleted) ProcessingState.AwaitingRecovery else ProcessingState.Error,
                        error = reason,
                    ) }
                }
            }
        }
    }

    fun recheckHostTurn(conversationId: String) {
        val state = displayedState.value
        if (state.conversationId == conversationId && state.processingState == ProcessingState.AwaitingRecovery) {
            startRemoteConversationObservation(conversationId)
        }
    }

    private fun startRemoteConversationObservation(convId: String) {
        if (runRegistry.current == null) {
            if (displayedState.value.conversationId != convId) return
            val session = executionSession
            if (!session.runtime.hasActiveGeneration()) session.state.value = displayedState.value
            runRegistry.enter(session) { startRemoteConversationObservation(convId) }
            return
        }
        val configuration = remoteObservationConfiguration ?: return
        if (executionSession.retired || _uiState.value.conversationId != convId) return
        if (executionSession.directHostHistory) {
            observeDirectHostHistory(convId, configuration)
            return
        }
        // One owner refresh per explicit foreground/reconnect subscription.
        // Failed hydration can retry here; unchanged periodic observations do not query authority.
        executionSession.permissionObservedIdentity = null
        executionSession.permissionObservedRecovery = null
        executionSession.permissionHydration.invalidate(forgetSuccess = true)
        val transport = webAgentProvider.journalTransport(configuration)
        val resume = webAgentProvider.resumeTransport(configuration)
        fun current() = !executionSession.retired && _uiState.value.conversationId == convId &&
            remoteObservationConfiguration === configuration
        remoteConversationObserver.start(executionScope,
            contextId = "$convId:${configuration.expectedHostId}:${configuration.clientId}",
            hostId = configuration.expectedHostId, clientId = configuration.clientId, conversationId = convId,
            initialKey = remoteObservationInitialKey, current = ::current,
            query = webAgentProvider.observationTransport(configuration),
            catchUp = { observation ->
                val receipt = com.nola.data.remote.api.decodeObservedSubmissionReceipt(
                    checkNotNull(observation.submissionReceipt) { "Observed Run has no source submission admission" },
                    configuration.expectedHostId, configuration.clientId, observation.key)
                val originating = withContext(Dispatchers.IO) { conversationRepo.readRemoteSubmissionIntent(convId) }
                if (!current()) return@start false
                withContext(Dispatchers.IO) {
                    if (originating == null) conversationRepo.adoptObservedRemoteRun(receipt)
                    else {
                        require(originating.identity == receipt.identity && originating.requestDigest == receipt.requestDigest)
                        conversationRepo.acceptRemoteSubmissionReceipt(receipt)
                    }
                }
                if (!current()) return@start false
                remoteSubmissionAdmitted = true
                remoteAdmissionReceipt = receipt
                val owner = remoteJournalTurn?.takeIf { it.conversationId == convId && it.runId == observation.key.runId &&
                    it.assistantMessageId == observation.key.assistantMessageId }
                    ?: com.nola.data.local.AndroidJournalTurn(configuration.expectedHostId, convId,
                        observation.key.runId, observation.key.assistantMessageId, observation.key.runId)
                remoteJournalTurn = owner; remoteJournalTransport = transport
                remoteObservationInitialKey = observation.key
                val received = withContext(Dispatchers.IO) {
                    val result = assistantJournal.catchUpRun(owner, transport, ::current, observation.admission,
                        observation.terminalSeal, observation.contextUsage)
                    val history = remoteObservationVisibleHeads
                    if (history.isNotEmpty()) assistantJournal.recoverVisible(configuration.expectedHostId, convId, history, transport, ::current)
                    result
                }
                if (current()) {
                    remoteObservationVisibleHeads = emptyList()
                    val window = withContext(Dispatchers.IO) { conversationRepo.getProjectionWindow(convId, null) }
                    if (current()) {
                        remoteJournalProjection = window.projection
                        val messages = CanonicalConversationProjector.project(window.projection)
                        val root = messages.find { it.id == owner.assistantMessageId }
                        _uiState.update { state -> if (!current()) state else state.copy(
                            messages = messages, historyBeforeOrdinal = window.beforeOrdinal, historyEventSequence = window.eventSequence, hasMoreHistory = window.hasMore,
                            activeResponseId = owner.assistantMessageId, activeResponseStartedAt = root?.createdAt,
                            journalResponse = root, currentResponse = root?.text.orEmpty(),
                            thinking = root?.let { decodeAgentThinkingFromMeta(it.meta) }.orEmpty(),
                            toolEvents = root?.let { decodeHostToolEventsFromMeta(it.meta) }.orEmpty(),
                        ).applyCanonicalContextUsage(window.projection.contextUsage) }
                    }
                }
                if (current()) {
                    executionSession.permissionSourceUnconfirmed = !(received.second && observation.canSubmit &&
                        observation.recovery == com.nola.data.remote.api.RemoteRunRecovery.Terminal)
                    if (executionSession.permissionObservedIdentity != receipt.identity ||
                        executionSession.permissionObservedRecovery != observation.recovery ||
                        received.second && observation.canSubmit) {
                        executionSession.permissionObservedIdentity = receipt.identity
                        executionSession.permissionObservedRecovery = observation.recovery
                        runCatching { refreshPermissionOwnerProjection() }
                    }
                }
                received.second
            },
            onObservation = { observation, terminalCommitted ->
                if (current()) {
                    val terminal = terminalCommitted && (observation.canSubmit || _uiState.value.expertContextOwner != null) &&
                        observation.recovery == com.nola.data.remote.api.RemoteRunRecovery.Terminal
                    var state = _uiState.value.copy(hostGoalInProgress = false, processingState = if (terminal) ProcessingState.Idle else ProcessingState.Streaming,
                        error = if (observation.recovery == com.nola.data.remote.api.RemoteRunRecovery.Inconsistent)
                            context.getString(R.string.chat_agent_error) else null)
                    // These are the original live nonce challenges, not trace
                    // text or a fabricated permission inferred from a Part.
                    state = state.copy(hostPermissionQueue = emptyList())
                    for (wire in observation.permissions) {
                        require(wire.getValue("canonical_run_id").jsonPrimitive.content == observation.key.runId)
                        val event = com.nola.data.remote.sse.decodeSsePayload(wire.toString(), null) as? SseEvent.PermissionRequest
                            ?: error("Observation permission is not a typed live challenge")
                        val permissionClient = if (observation.goalExecution != null && event.clientId == "web-goal")
                            "web-goal" else configuration.clientId
                        require(observation.submissionReceipt != null || permissionClient == "web-goal")
                        val next = acceptHostPermissionEvent(state, event, convId, configuration.expectedHostId,
                            permissionClient, System.currentTimeMillis() / 1_000L)
                            ?: error("Observation permission identity mismatch")
                        state = next
                    }
                    permissionSession.setHostRequests(if (terminal) emptyList() else state.hostPermissionQueue)
                    if (terminal) executionSession.markTerminalCommitted()
                    if (terminal) state = state.copy(activeResponseId = null, activeResponseStartedAt = null,
                        hostPermissionQueue = emptyList(), thinkingFinished = true)
                    _uiState.update { if (current()) state else it }
                    val resultKind = (observation.terminalSeal?.get("result") as? JsonObject)
                        ?.get("value")?.let { it as? JsonObject }?.get("kind")?.jsonPrimitive?.content
                    if(terminal)presentSealedRunResult(convId,observation.terminalSeal?.get("result") as? JsonObject)
                    if (terminal && resultKind in setOf("answered", "action_completed")) wakeRemoteUiQueue(convId)
                }
            },
            onAbsent = {
                if (current()) {
                    permissionSession.setHostRequests(emptyList())
                    val terminalSubmission = remoteSubmissionIntent?.phase in setOf(
                        com.nola.data.remote.api.RemoteSubmissionPhase.Rejected,
                        com.nola.data.remote.api.RemoteSubmissionPhase.Cancelled)
                    _uiState.update { it.withRemoteOwnerAbsent(preserveSubmissionOutcome = terminalSubmission) }
                    executionSession.permissionSourceUnconfirmed = false
                    if (!terminalSubmission) wakeRemoteUiQueue(convId)
                }
            },
            onUnavailable = { failure ->
                if (current()) _uiState.update { it.copy(processingState = ProcessingState.BuildingContext,
                    error = failure.message ?: context.getString(R.string.chat_agent_error)) }
            },
            resume = { key ->
                // Only an authenticated resume_required snapshot grants this
                // exact operation. The normal submission endpoint is never used.
                resume(key).collect { event -> if (current()) handleAgentEvent(event, convId) }
            }, reconcileSubmission = { reconcileRemoteSubmissionBeforeRun(convId, configuration, ::current) },
            admittedKey = { remoteObservationInitialKey.takeIf { _uiState.value.activeResponseId != null } },
            stopAtTerminal = _uiState.value.expertContextOwner != null,
            presentHostExecution = { observation ->
                val pending = withContext(Dispatchers.IO) { conversationRepo.readRemoteSubmissionIntent(convId) }
                require(pending == null) { "A Host execution cannot acknowledge a mobile submission" }
                if (current()) {
                    remoteAdmissionReceipt = null
                    remoteSubmissionAdmitted = false
                    executionSession.permissionSourceUnconfirmed = !observation.canSubmit
                    permissionSession.setHostRequests(emptyList())
                    _uiState.update { state -> state.copy(
                        hostGoalInProgress = observation.goalExecution != null && !observation.canSubmit,
                        processingState = if (observation.canSubmit) ProcessingState.Idle else ProcessingState.AwaitingRecovery,
                        activeResponseId = null, activeResponseStartedAt = null,
                        hostPermissionQueue = emptyList(), error = null,
                    ) }
                }
            })
    }

    private suspend fun reconcileRemoteSubmissionBeforeRun(convId: String, configuration: WebAgentProvider.Config,
        current: () -> Boolean): Boolean {
        val intent = withContext(Dispatchers.IO) { conversationRepo.readRemoteSubmissionIntent(convId) } ?: return true
        require(intent.identity.sourceHostId == configuration.expectedHostId && intent.identity.clientId == configuration.clientId)
        if (!current()) return false
        remoteSubmissionIntent = intent
        if (intent.phase == com.nola.data.remote.api.RemoteSubmissionPhase.Admitted) {
            remoteSubmissionAdmitted = true
            remoteObservationInitialKey = com.nola.data.remote.api.RemoteRunKey(convId, intent.identity.submissionId, intent.identity.assistantMessageId)
            return true
        }
        _uiState.update { it.copy(processingState = ProcessingState.BuildingContext,
            activeResponseId = intent.identity.assistantMessageId) }
        val digest = intent.requestDigest ?: return false // Never posted; explicit local abandon remains available.
        val query = com.nola.data.remote.api.remoteSubmissionReconciliationRequest(intent.identity, digest)
        val raw = webAgentProvider.submissionTransport(configuration)(query).getValue("result")
        if (!current() || raw !is JsonObject) return false // null is unknown, never rejection/idle.
        acceptRemoteSubmissionReceipt(raw, configuration, intent)
        return remoteSubmissionIntent?.phase in setOf(com.nola.data.remote.api.RemoteSubmissionPhase.Admitted,
            com.nola.data.remote.api.RemoteSubmissionPhase.Rejected, com.nola.data.remote.api.RemoteSubmissionPhase.Cancelled)
    }

    private suspend fun acceptRemoteSubmissionReceipt(wire: JsonObject, configuration: WebAgentProvider.Config,
        intent: com.nola.data.remote.api.RemoteSubmissionIntent = checkNotNull(remoteSubmissionIntent)) {
        val loadGeneration = conversationLoads.currentGeneration()
        val receipt = com.nola.data.remote.api.decodeRemoteSubmissionReceipt(wire, intent.identity, checkNotNull(intent.requestDigest))
        require(receipt.identity.sourceHostId == configuration.expectedHostId && receipt.identity.clientId == configuration.clientId)
        val accepted = withContext(Dispatchers.IO) { conversationRepo.acceptRemoteSubmissionReceipt(receipt) }
        require(accepted.identity == intent.identity && accepted.requestDigest == intent.requestDigest)
        if (!isExecutionCurrent(loadGeneration) || _uiState.value.conversationId != intent.identity.conversationId ||
            remoteSubmissionIntent?.identity?.let { it != intent.identity } == true) return
        remoteSubmissionIntent = accepted
        when (accepted.phase) {
            com.nola.data.remote.api.RemoteSubmissionPhase.Admitted -> {
                retireSubmittedDraft()
                remoteSubmissionAdmitted = true
                remoteAdmissionReceipt = receipt
                val run = checkNotNull(receipt.admission).getValue("identity").jsonObject.getValue("run_id").jsonPrimitive.content
                val owner = remoteJournalTurn?.takeIf { it.hostId == configuration.expectedHostId && it.conversationId == intent.identity.conversationId
                    && it.submissionId == intent.identity.submissionId && it.assistantMessageId == intent.identity.assistantMessageId }
                    ?: com.nola.data.local.AndroidJournalTurn(configuration.expectedHostId, intent.identity.conversationId,
                        intent.identity.submissionId, intent.identity.assistantMessageId)
                owner.runId = run
                remoteJournalTurn = owner
                remoteJournalTransport = webAgentProvider.journalTransport(configuration)
                remoteObservationInitialKey = com.nola.data.remote.api.RemoteRunKey(intent.identity.conversationId, run, intent.identity.assistantMessageId)
                runCatching { refreshPermissionOwnerProjection() }
            }
            com.nola.data.remote.api.RemoteSubmissionPhase.Rejected, com.nola.data.remote.api.RemoteSubmissionPhase.Cancelled -> {
                remoteSubmissionAdmitted = false; permissionSession.clear()
                _uiState.update { it.copy(processingState = ProcessingState.Idle, activeResponseId = null, currentResponse = "", replyProgress = null,
                    hostPermissionQueue = emptyList(), messages = it.messages.filterNot { message -> message.id in setOf(intent.identity.userMessageId, intent.identity.assistantMessageId) },
                    error = if (mainExpertRequiresTools(receipt.rejectionCode)) context.getString(R.string.expert_main_requires_tools) else receipt.rejectionCode) }
            }
            else -> _uiState.update { it.copy(processingState = ProcessingState.BuildingContext) }
        }
    }

    private suspend fun refreshUnknownEffectRecovery(conversation: Conversation, runId: String?, generation: Long): Boolean {
        fun current() = isExecutionCurrent(generation) && _uiState.value.conversationId == conversation.id
        try {
            val snapshot = withContext(Dispatchers.IO) {
                val pending = agentTurnService.pendingUnknownRecovery(conversation.id)
                if (pending != null) {
                    UnknownEffectRecoveryPresentation(conversation.id, pending.decision.runId, generation,
                        descriptor = null, inspection = null, pending = pending)
                } else if (runId != null) {
                    val descriptor = agentTurnService.recoveryDescriptor(conversation.id, conversation.title.orEmpty(), runId)
                    agentTurnService.inspectUnknownRecovery(descriptor)?.takeIf { it.targets.isNotEmpty() }?.let {
                        UnknownEffectRecoveryPresentation(conversation.id, runId, generation, descriptor, it, null)
                    }
                } else null
            }
            if (current()) updateChat { it.copy(unknownEffectRecovery = snapshot,
                processingState = if (snapshot != null) ProcessingState.AwaitingRecovery else it.processingState) }
            return current()
        } catch (failure: Exception) {
            if (failure is kotlinx.coroutines.CancellationException) throw failure
            if (current()) updateChat { it.copy(error = context.getString(R.string.chat_unknown_check_failed)) }
            return false
        }
    }

    fun inspectUnknownEffects() {
        val state = _uiState.value
        val conversationId = state.conversationId ?: return
        if (state.currentModel?.source == ModelInfo.ModelSource.WebHost || turnRuntime.hasActiveGeneration()) return
        val generation = conversationLoads.currentGeneration()
        launchCancellable(onError = {
            if (_uiState.value.conversationId == conversationId && conversationLoads.currentGeneration() == generation) {
                updateChat { it.copy(error = context.getString(R.string.chat_unknown_check_failed)) }
            }
        }) {
            val conversation = conversationRepo.getConversation(conversationId) ?: return@launchCancellable
            val projection = withContext(Dispatchers.IO) { conversationRepo.getProjectionWindow(conversationId, null).projection }
            refreshUnknownEffectRecovery(conversation, projection.activeRun?.runId, generation)
        }
    }

    fun resolveUnknownEffects(snapshot: UnknownEffectRecoveryPresentation,
                              decision: com.nola.data.local.UnknownEffectRecoveryDecision?) {
        fun current() = snapshot.owns(_uiState.value.conversationId, conversationLoads.currentGeneration()) &&
            _uiState.value.unknownEffectRecovery == snapshot
        if (!current() || _uiState.value.resolvingUnknownEffects || turnRuntime.hasActiveGeneration()) return
        if (snapshot.pending == null) {
            val inspection = snapshot.inspection ?: return
            if (decision == null || decision.conversationId != snapshot.conversationId || decision.runId != snapshot.runId ||
                decision.invocationConfigDigest != inspection.invocationConfigDigest) return
            when (decision.choice.kind) {
                com.nola.data.local.UnknownEffectRecoveryChoice.Kind.AuthorizeRiskRetry ->
                    if (!inspection.retryAllowed || decision.targets.size != 1 || !inspection.targets.contains(decision.targets.single())) return
                com.nola.data.local.UnknownEffectRecoveryChoice.Kind.KeepUnknownBlocked ->
                    if (inspection.independentPendingEffects != 0L || decision.targets != inspection.targets) return
            }
        } else if (decision != null) return
        // Once generated, the request identity and time are never replaced on a transport retry.
        val requestId = UUID.randomUUID().toString()
        _uiState.update { it.copy(resolvingUnknownEffects = true) }
        viewModelScope.launch {
            try {
                val reply = withContext(Dispatchers.IO) {
                    snapshot.pending?.let(agentTurnService::recoverUnknownRecovery)
                        ?: agentTurnService.submitUnknownRecovery(checkNotNull(decision), requestId)
                }
                if (!current()) return@launch
                when (reply.outcome) {
                    com.nola.data.local.UnknownEffectRecoveryReply.Outcome.RetryAuthorized -> {
                        val conversation = conversationRepo.getConversation(snapshot.conversationId) ?: return@launch
                        refreshUnknownEffectRecovery(conversation, snapshot.runId, snapshot.loadGeneration)
                        if (snapshot.owns(_uiState.value.conversationId, conversationLoads.currentGeneration()) &&
                            _uiState.value.unknownEffectRecovery == null) {
                            resumeExistingDeviceRun(conversation, snapshot.runId)
                        }
                    }
                    com.nola.data.local.UnknownEffectRecoveryReply.Outcome.UnknownPreservedBlocked -> {
                        val seal = withContext(Dispatchers.IO) {
                            agentTurnService.unknownRecoveryTerminal(snapshot.conversationId, snapshot.runId,
                                snapshot.descriptor?.assistantMessageId)
                        }
                        check(seal?.result?.get("value")?.jsonObject?.get("kind")?.jsonPrimitive?.content == "blocked")
                        if (current()) {
                            _uiState.update { it.copy(processingState = ProcessingState.Idle, unknownEffectRecovery = null) }
                            loadConversation(snapshot.conversationId)
                        }
                    }
                    else -> {
                        if (current()) _uiState.update { it.copy(unknownEffectRecovery = null,
                            error = context.getString(R.string.chat_unknown_changed)) }
                    }
                }
            } catch (failure: Exception) {
                if (failure is kotlinx.coroutines.CancellationException) throw failure
                if (current()) {
                    val conversation = conversationRepo.getConversation(snapshot.conversationId)
                    if (conversation != null) refreshUnknownEffectRecovery(conversation, snapshot.runId, snapshot.loadGeneration)
                    if (snapshot.owns(_uiState.value.conversationId, conversationLoads.currentGeneration()))
                        _uiState.update { it.copy(error = context.getString(R.string.chat_unknown_pending)) }
                }
            } finally {
                if (snapshot.owns(_uiState.value.conversationId, conversationLoads.currentGeneration()))
                    _uiState.update { it.copy(resolvingUnknownEffects = false) }
            }
        }
    }

    private fun resumeExistingDeviceRun(conversation: Conversation, runId: String) {
        val key = composerDrafts.ownerKey(conversation.id)
        if (runRegistry.find(key)?.runtime?.hasOutstandingGeneration() == true || runId.isBlank()) return
        if (conversation.selectedModelInfo?.source == ModelInfo.ModelSource.Local && !runRegistry.localAvailable(key)) {
            _uiState.update { it.copy(error = context.getString(R.string.chat_error_waiting_execution_resource)) }; return
        }
        val session = runRegistry.beginExecution(key, _uiState.value)
        try {
            if (conversation.selectedModelInfo?.source == ModelInfo.ModelSource.Local) check(runRegistry.acquireLocal(session))
            session.runtime.bindOwner(conversation.id)
            runRegistry.start(session) {
                try {
                    val state = _uiState.value
                    val toolPlan = localToolPlan(conversation.id, state)
                    val descriptor = withContext(Dispatchers.IO) { agentTurnService.recoveryDescriptor(conversation.id, conversation.title.orEmpty(), runId) }
                    _uiState.update { it.bindRecoveredAssistant(descriptor) }
                    runDeviceAgentResponse("", conversation.id, null, state, toolPlan, emptyList(), descriptor, recoverExistingRun = true)
                } catch (e: Exception) {
                    if (e is CancellationException) throw e
                    Log.e("ChatViewModel", "Existing Run recovery failed", e)
                    _uiState.update { it.copy(processingState = ProcessingState.AwaitingRecovery, error = e.message ?: context.getString(R.string.common_unknown_error)) }
                } finally { clearGenerationJobIfCurrent(coroutineContext[Job]) }
            }
        } catch (error: Throwable) { runRegistry.releaseLocal(session); runRegistry.remove(key); throw error }
    }

    fun locateCompactionSource(request: CompactionSourceNavigator.Request) {
        val initial = _uiState.value
        if (!CompactionSourceNavigator.accepts(request, initial.conversationId, initial.messages)) return
        val conversationId = request.conversationId; val sourceItemIds = request.sourceItemIds
        conversationLoads.cancelCompactionLookup()
        CompactionSourceNavigator.targetMessageId(sourceItemIds, initial.messages)?.let { target ->
            updateChat { it.copy(compactionSourceTargetId = target, compactionSourceRequest = it.compactionSourceRequest + 1, compactionSourceStatus = CompactionSourceStatus.Idle) }
            return
        }
        val loadGeneration = conversationLoads.currentGeneration()
        conversationLoads.startCompactionLookup(viewModelScope) {
            fun isCurrentFor(convId: String?) = CompactionSourceNavigator.isCurrentLookup(conversationId, convId, loadGeneration, conversationLoads.currentGeneration())
            fun isCurrentLookup() = isCurrentFor(_uiState.value.conversationId)
            fun acceptsCurrent() = isCurrentLookup() && CompactionSourceNavigator.accepts(request, _uiState.value.conversationId, _uiState.value.messages)
            val stagedOlderPages = mutableListOf<List<ConversationMessage>>()
            var stagedBeforeOrdinal: Long? = null; var stagedHasMore = false
            fun finishWithoutPages(status: CompactionSourceStatus) {
                if (isCurrentLookup()) updateChat { if (isCurrentFor(it.conversationId)) it.copy(compactionSourceStatus = status) else it }
            }
            fun commit(status: CompactionSourceStatus, target: String? = null) {
                if (!isCurrentLookup()) return
                updateChat { state ->
                    when {
                        !isCurrentFor(state.conversationId) -> state
                        !CompactionSourceNavigator.accepts(request, state.conversationId, state.messages) -> state.copy(compactionSourceStatus = CompactionSourceStatus.Failed)
                        else -> state.copy(
                            messages = CompactionSourceNavigator.mergeFetchedOlderPages(stagedOlderPages, state.messages),
                            historyBeforeOrdinal = stagedBeforeOrdinal, hasMoreHistory = stagedHasMore,
                            compactionSourceTargetId = target,
                            compactionSourceRequest = if (target != null) state.compactionSourceRequest + 1 else state.compactionSourceRequest,
                            compactionSourceStatus = status,
                        )
                    }
                }
            }
            suspend fun fetchWindow(beforeOrdinal: Long?) = try {
                withContext(Dispatchers.IO) { conversationRepo.getProjectionWindow(conversationId, beforeOrdinal) }
            } catch (c: CancellationException) { throw c } catch (_: Exception) { finishWithoutPages(CompactionSourceStatus.Failed); null }

            updateChat { if (isCurrentLookup()) it.copy(compactionSourceStatus = CompactionSourceStatus.Loading) else it }
            val initialWindow = fetchWindow(null) ?: return@startCompactionLookup
            if (!acceptsCurrent() || initialWindow.projection.conversationId != conversationId) { finishWithoutPages(CompactionSourceStatus.Failed); return@startCompactionLookup }
            val expectedRevision = initialWindow.projection.revision; val expectedEventSequence = initialWindow.eventSequence
            var requestFoundInSnapshot = CompactionSourceNavigator.accepts(request, conversationId, initialWindow.projection)
            var cursor = initialWindow.beforeOrdinal; var hasMore = initialWindow.hasMore
            stagedBeforeOrdinal = cursor; stagedHasMore = hasMore
            while (hasMore && cursor != null) {
                if (!acceptsCurrent()) { finishWithoutPages(CompactionSourceStatus.Failed); return@startCompactionLookup }
                val previousCursor = cursor ?: break
                val window = fetchWindow(previousCursor) ?: return@startCompactionLookup
                if (!acceptsCurrent() || !CompactionSourceNavigator.belongsToSnapshot(window, conversationId, expectedRevision, expectedEventSequence)) {
                    finishWithoutPages(CompactionSourceStatus.Failed); return@startCompactionLookup
                }
                val older = CanonicalConversationProjector.project(window.projection)
                stagedOlderPages.add(older)
                requestFoundInSnapshot = requestFoundInSnapshot || CompactionSourceNavigator.accepts(request, conversationId, older)
                stagedBeforeOrdinal = window.beforeOrdinal; stagedHasMore = window.hasMore
                val target = CompactionSourceNavigator.targetMessageId(sourceItemIds, older)
                if (target != null) { if (requestFoundInSnapshot) commit(CompactionSourceStatus.Idle, target) else finishWithoutPages(CompactionSourceStatus.Failed); return@startCompactionLookup }
                if (!CompactionSourceNavigator.canContinue(previousCursor, window.beforeOrdinal, window.hasMore)) break
                cursor = window.beforeOrdinal; hasMore = window.hasMore; kotlinx.coroutines.yield()
            }
            if (requestFoundInSnapshot) commit(CompactionSourceStatus.Unavailable) else finishWithoutPages(CompactionSourceStatus.Failed)
        }
    }

    fun consumeCompactionSourceTarget(request: Long) {
        updateChat { it.consumeCompactionSourceTarget(request) }
    }

    internal suspend fun availableToolsets() = withContext(Dispatchers.IO) {
        com.nola.data.local.CustomToolsRepository(applicationRuntime).listToolsets().filter { it.enabled }
    }

    internal fun toolsetOwner(id: String?) = id ?: composerDrafts.ownerKey(null).removePrefix("draft:")

    internal suspend fun conversationToolsets(id: String, selected: List<String>? = null) = withContext(Dispatchers.IO) {
        val snapshot = if (selected == null) applicationRuntime.conversationRuntimeSnapshot(id)
            else applicationRuntime.patchConversationControlState(id, com.nola.data.local.ConversationControlPatch(activeToolsetIds = selected))
        snapshot.control.activeToolsetIds
    }

    fun newConversation() {
        composerDrafts.flushPendingDebounces()
        selectedConversationAgentIds.value = emptySet(); selectedConversationAgentRevisions.clear(); selectedConversationAgentParticipants.clear(); expertPickerSource = null; expertRejoinRequest.value = null; expertRejoinError.value = null
        modelSelectionGeneration += 1
        conversationLoads.beginRequest()
        _uiState.update { it.newConversationPresentation(defaultPermissionMode) }
        _uiState.update { it.copy(currentModel = null, currentParameters = ModelParameters()) }
        composerDrafts.beginNewDraft { loadAvailableModels() }
    }

    fun deleteConversation(convId: String) {
        val ownerKey = composerDrafts.ownerKey(convId)
        val activeSession = runRegistry.find(ownerKey)
        val activeState = activeSession?.state?.value
        val wasBlocking = activeState?.processingState?.blocksInput == true
        val usedWebHost = activeState?.currentModel?.source == ModelInfo.ModelSource.WebHost
        val cachedV2SessionId = activeState?.v2SessionId?.takeIf(String::isNotBlank)
        val activeConfig = activeSession?.configuration ?: remoteObservationConfiguration ?: webAgentProvider.config
        val activeHostBinding = activeState?.executionHostBinding
        val admittedCancelIdentity = activeSession?.receipt?.identity ?: activeSession?.submission?.takeIf { it.phase == RemoteSubmissionPhase.Admitted }?.identity
        if (wasBlocking && !usedWebHost) cancelGeneration(ownerKey, activeState?.activeResponseId)
        else if (wasBlocking) {
            activeSession?.v2DeltaCoalescer?.flush(activeSession.state); activeSession?.v2DeltaCoalescer?.reset()
            activeSession?.directHistoryJob?.cancel(); activeSession?.runtime?.cancelGeneration()
        }
        if (_messageEditDraft.value?.input?.sourceConversationId == convId) _messageEditDraft.value = null
        viewModelScope.launch {
            val (remoteCfg, remoteId, hasHostSessionMapping) = withContext(Dispatchers.IO) {
                val binding = activeHostBinding ?: runCatching { conversationRepo.getConversation(convId) }.getOrNull()?.executionHostBinding
                val cfg = binding?.let { runCatching { resolveBoundHost(it) }.getOrNull() } ?: activeConfig
                val savedRef = runCatching { hostSessionReference(convId) }
                val reference = savedRef.getOrNull()
                // Removing a handoff bookmark must not stop or delete the computer's conversation.
                if (savedRef.isFailure || reference?.get("handoff") == JsonPrimitive(true)) Triple(null, null, reference != null)
                else Triple(cfg, cachedV2SessionId ?: reference?.get("session")?.jsonPrimitive?.contentOrNull, reference != null)
            }
            continuity.leave(convId)
            if (wasBlocking && usedWebHost && remoteCfg != null) {
                runCatching {
                    if (admittedCancelIdentity != null && admittedCancelIdentity.conversationId == convId) webAgentProvider.cancelAdmittedSubmission(admittedCancelIdentity, remoteCfg)
                    else webAgentProvider.v2CancelConversation(remoteId ?: convId, remoteCfg)
                }
            }
            if (remoteCfg != null && remoteId != null) runCatching { webAgentProvider.v2DeleteConversation(remoteId, remoteCfg) }
            runCatching { conversationRepo.deleteConversation(convId) }.onSuccess {
                if (hasHostSessionMapping || remoteId != null) withContext(Dispatchers.IO) { runCatching { applicationRuntime.deleteProductSetting(hostSessionKey(convId)) } }
                runRegistry.remove(ownerKey)
                runCancellable { composerDrafts.remove(convId) }.onFailure { conversationListError.value = it.localizedMessage ?: it.toString() }
                conversationPreviews.update { it - convId }; conversationExperts.update { it - convId }; conversationActivity.update { it - convId }
                directory.update { rows -> rows?.filterNot { it.id == convId } }
                if (displayedState.value.conversationId == convId) newConversation()
            }.onFailure { error ->
                if (error is CancellationException) throw error
                conversationListError.value = error.message ?: error.toString()
            }
        }
    }

    fun setAgentMode(enabled: Boolean) {
        updateChat { it.copy(agentMode = enabled) }
        viewModelScope.launch { prefs.setAgentModeEnabled(enabled) }
    }

    private suspend fun syncConversationControlState(
        conversationId: String?,
        patch: com.nola.data.local.ConversationControlPatch,
    ) {
        val id = conversationId?.takeIf { it.isNotBlank() } ?: return
        withContext(Dispatchers.IO) {
            runCatching { applicationRuntime.patchConversationControlState(id, patch) }
        }
    }

    suspend fun savePermissionMode(mode: com.nola.core.AndroidAgentPermissionMode) {
        val session = executionSession
        if (runRegistry.current == null && !session.runtime.hasActiveGeneration()) session.state.value = displayedState.value
        withContext(runRegistry.scope(session).coroutineContext) { savePermissionModeForOwner(mode) }
    }

    private suspend fun refreshPermissionOwnerProjection(session: ChatRunSession = executionSession): com.nola.data.local.PermissionConfigurationOwner {
        check(!session.retired)
        val state = session.state.value
        val conversationId = state.conversationId ?: return com.nola.data.local.PermissionConfigurationOwner.Inactive
        val configuration = session.configuration
        val knownRun = session.receipt?.takeIf { it.phase == com.nola.data.remote.api.RemoteSubmissionPhase.Admitted }?.identity?.submissionId
            ?: session.journalTurn?.runId
        try {
            val facts = withContext(Dispatchers.IO) {
                assistantJournal.permissionOwnerFacts(conversationId, configuration?.expectedHostId, configuration?.clientId,
                    knownRun, session.permissionSourceUnconfirmed || session.submission?.phase in setOf(
                        com.nola.data.remote.api.RemoteSubmissionPhase.Prepared, com.nola.data.remote.api.RemoteSubmissionPhase.Bound))
            }
            check(!session.retired && session.state.value.conversationId == conversationId && session.configuration === configuration)
            if (facts is com.nola.data.local.PermissionConfigurationOwner.Remote) {
                session.receipt?.let { require(it.phase == com.nola.data.remote.api.RemoteSubmissionPhase.Admitted && it.identity == facts.identity) }
            }
            session.state.update { it.copy(permissionConfigurationOwner = facts) }
            if (facts is com.nola.data.local.PermissionConfigurationOwner.Remote && configuration != null &&
                !session.state.value.permissionSaving) {
                val generation = session.permissionHydration.begin(facts.identity) ?: return facts
                runRegistry.scope(session).launch {
                    try {
                        val saved = webAgentProvider.permissionConfiguration(
                            com.nola.data.remote.api.RemoteRunKey(facts.identity.conversationId, facts.identity.submissionId,
                                facts.identity.assistantMessageId), configuration)
                        if (session.retired || session.configuration !== configuration ||
                            session.state.value.permissionConfigurationOwner != facts ||
                            !session.permissionHydration.finish(facts.identity, generation, succeeded = true)) return@launch
                        observeRemotePermissionPolicy(facts.identity, configuration, saved, session.state.value.permissionMode)
                    } catch (cancelled: kotlinx.coroutines.CancellationException) {
                        throw cancelled
                    } catch (_: Exception) {
                        // Retry only at the next selection/reconnect owner boundary, never per token.
                    } finally {
                        session.permissionHydration.finish(facts.identity, generation, succeeded = false)
                    }
                }
            }
            return facts
        } catch (failure: Throwable) {
            session.state.update { it.copy(permissionConfigurationOwner = null) }
            throw failure
        }
    }

    fun retrySavePermissionMode() =
        selectPermissionMode(displayedState.value.failedPermissionMode ?: displayedState.value.permissionMode)

    fun selectPermissionMode(mode: com.nola.core.AndroidAgentPermissionMode) {
        viewModelScope.launch {
            try { savePermissionMode(mode) }
            catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
            catch (_: Throwable) { /* savePermissionModeForOwner already updated permissionSaveFailed and reverted mode */ }
        }
    }

    private suspend fun savePermissionModeForOwner(mode: com.nola.core.AndroidAgentPermissionMode) {
        val session = executionSession
        val conversationId = _uiState.value.conversationId
        val remoteConfiguration = remoteObservationConfiguration
        if (_uiState.value.permissionSaving) return
        val previousMode = _uiState.value.permissionMode
        session.permissionHydration.invalidate()
        _uiState.update {
            it.copy(
                permissionMode = mode,
                permissionSaving = true,
                permissionSaveFailed = false,
                failedPermissionMode = null,
            )
        }
        try {
            var committedRevision = 0L
            val policyOwner = refreshPermissionOwnerProjection()
            val baselineRevision = conversationId?.let {
                checkNotNull(conversationRepo.getConversation(it)).configurationRevision
            }
            if (policyOwner is com.nola.data.local.PermissionConfigurationOwner.Remote) {
                checkNotNull(remoteConfiguration) { "The active Host permission owner must be reconnected before saving" }
                val identity = policyOwner.identity
                val key = com.nola.data.remote.api.RemoteRunKey(identity.conversationId, identity.submissionId, identity.assistantMessageId)
                val baseline = webAgentProvider.permissionConfiguration(key, remoteConfiguration)
                check(refreshPermissionOwnerProjection() == policyOwner && !session.retired) { "The permission Run owner changed before saving" }
                val remoteSaved = if (baseline["permission_profile"]?.jsonPrimitive?.content == mode.wireValue) baseline else
                    webAgentProvider.permissionConfiguration(key, remoteConfiguration,
                        checkNotNull(baseline["configuration_revision"]?.jsonPrimitive?.content?.toLongOrNull()), mode)
                observeRemotePermissionPolicy(identity, remoteConfiguration, remoteSaved, mode)
                session.permissionHydration.confirm(identity)
            } else if (conversationId != null && (_uiState.value.executionHostBinding != null ||
                    _uiState.value.currentModel?.source == ModelInfo.ModelSource.WebHost)) {
                checkNotNull(remoteConfiguration) { context.getString(R.string.chat_permission_state_failed) }
                val remoteId = _uiState.value.v2SessionId?.takeIf { it.isNotBlank() }
                    ?: readHostSession(remoteConfiguration.expectedHostId, conversationId)
                    ?: conversationId
                val saved = webAgentProvider.patchConversationRuntimeState(
                    conversationId = remoteId,
                    patch = com.nola.data.local.ConversationControlPatch(permissionProfile = mode.wireValue),
                    configuration = remoteConfiguration,
                )
                check(saved.control.permissionProfile == mode.wireValue) { context.getString(R.string.chat_permission_state_failed) }
            }
            check(!session.retired && refreshPermissionOwnerProjection() == policyOwner) { "The permission Run owner changed before the local mirror save" }
            if (conversationId != null) {
                conversationRepo.updatePermissionMode(conversationId, mode.wireValue,
                    checkNotNull(baselineRevision), checkNotNull(policyOwner))
                val committed = checkNotNull(conversationRepo.getConversation(conversationId))
                check(committed.permissionMode == mode.wireValue && withContext(Dispatchers.IO) {
                    applicationRuntime.conversationPermissionMode(conversationId) == mode
                }) { context.getString(R.string.chat_permission_state_failed) }
                committedRevision = committed.configurationRevision
            } else {
                val draft = _uiState.value
                composerDrafts.savePendingConfiguration(composerDrafts.ownerKey(null), (composerDrafts.pendingConfiguration()
                    ?: ConversationDraftRepository.Configuration(draft.currentModel, draft.currentParameters, userConfigured = false, hostBinding = draft.executionHostBinding))
                    .copy(permissionMode = mode))
            }
            _uiState.update {
                if (it.conversationId == conversationId) it.copy(
                    permissionMode = mode,
                    permissionSaving = false,
                    permissionSaveFailed = false,
                    failedPermissionMode = null,
                    configurationRevision = maxOf(it.configurationRevision, committedRevision),
                ) else it
            }
        } catch (error: Throwable) {
            _uiState.update {
                if (it.conversationId == conversationId) {
                    it.copy(
                        permissionMode = previousMode,
                        permissionSaving = false,
                        permissionSaveFailed = true,
                        failedPermissionMode = mode,
                    )
                } else it
            }
            throw error
        }
    }

    private fun observeRemotePermissionPolicy(owner: com.nola.data.remote.api.RemoteSubmissionIdentity,
                                             configuration: WebAgentProvider.Config, saved: JsonObject,
                                             mode: com.nola.core.AndroidAgentPermissionMode) {
        val savedRevision = checkNotNull(saved["configuration_revision"]?.jsonPrimitive?.content?.toLongOrNull())
        fun current() = !executionSession.retired && _uiState.value.conversationId == owner.conversationId &&
            _uiState.value.permissionConfigurationOwner == com.nola.data.local.PermissionConfigurationOwner.Remote(owner)
        _uiState.update { state -> if (!current()) state else state.copy(
            permissionPolicyRunId = saved["active_run_id"]?.jsonPrimitive?.content?.takeUnless { it == "null" },
            permissionPolicyRevision = savedRevision,
            remotePermissionApplicationState = saved["state"]?.jsonPrimitive?.content,
            remotePermissionPolicy = (saved["active_policy"] as? JsonObject)?.let {
                NolaJson.Default.decodeFromJsonElement<com.nola.core.AgentActivePermissionPolicy>(it)
            }) }
        // A later mirror CAS failure must not hide a source-side policy ACK.
        executionScope.launch {
            var applicationState = saved["state"]?.jsonPrimitive?.content
            val key = com.nola.data.remote.api.RemoteRunKey(owner.conversationId,
                owner.submissionId, owner.assistantMessageId)
            while (current() && remoteObservationConfiguration === configuration &&
                _uiState.value.permissionPolicyRevision == savedRevision &&
                _uiState.value.permissionPolicyRunId == owner.submissionId) {
                if (applicationState != "pending") break
                kotlinx.coroutines.delay(750)
                if (!current()) break
                val next = runCatching { webAgentProvider.permissionConfiguration(key, configuration, minimumPolicyRevision = savedRevision) }.getOrNull() ?: break
                if (!current()) break
                applicationState = next["state"]?.jsonPrimitive?.content
                val nextPolicy = (next["active_policy"] as? JsonObject)?.let {
                    NolaJson.Default.decodeFromJsonElement<com.nola.core.AgentActivePermissionPolicy>(it)
                }
                _uiState.update { state -> if (!current() || state.permissionPolicyRevision != savedRevision) state else
                    state.copy(remotePermissionPolicy = nextPolicy,
                        remotePermissionApplicationState = applicationState,
                        permissionPolicyRunId = next["active_run_id"]?.jsonPrimitive?.content?.takeUnless { it == "null" }) }
            }
        }
    }

    fun setHybridDeviceToolsEnabled(enabled: Boolean) {
        updateChat { it.copy(hybridDeviceToolsEnabled = enabled) }
        viewModelScope.launch { prefs.setHybridDeviceToolsEnabled(enabled) }
    }

    fun setHybridDeviceCapability(capability: String, enabled: Boolean) {
        updateChat { state ->
            val capabilities = state.hybridDeviceCapabilities.toMutableSet()
            if (enabled) capabilities += capability else capabilities -= capability
            state.copy(hybridDeviceCapabilities = capabilities)
        }
        viewModelScope.launch { prefs.setHybridDeviceCapability(capability, enabled) }
    }

    suspend fun forgetHostPairing(confirmedId: String) {
        val target = HostConversationTarget(displayedState.value)
        check(confirmedId.isNotBlank() && target.hostId == confirmedId)
        val host = prefs.listSavedWebHosts().single { it.identity == confirmedId }
        target.binding?.let { check(it.baseURL == host.address && it.tlsCertificateSHA256.orEmpty() == host.pin) }
        check(HostConversationTarget(displayedState.value) == target)
        withContext(kotlinx.coroutines.NonCancellable) {
            prefs.removeWebHost(host, requireActive = true, onRemoved = tailcatTransport::forgetRelayTunnel)
            val config = webAgentProvider.config
            if (config == null || config.expectedHostId == confirmedId && config.hostBaseUrl == host.address) {
                webAgentProvider.config = null
                if (modelService.currentModelSource == "web-host") modelService.usePlaceholder()
            }
            if (displayedState.value.executionHostBinding == target.binding) modelSelectionGeneration++
            clearRetiredHost(host.address, host.pin, confirmedId)
            loadAvailableModels()
        }
    }

    // Retire only the old endpoint. Neither a new default nor a matching display
    // identity can silently redirect the conversation or change its draft.
    private fun clearRetiredHost(address: String, pin: String, confirmedId: String? = null) {
        fun disconnected(state: ChatUiState): ChatUiState {
            val binding = state.executionHostBinding
            if (binding == null && confirmedId == null) return state
            if (binding != null && (binding.baseURL != address || binding.tlsCertificateSHA256.orEmpty() != pin)) return state
            if (confirmedId != null && state.pairedHostIdentity.isNotEmpty() && state.pairedHostIdentity != confirmedId) return state
            return state.withoutHostCapabilities().copy(
                pairedHostIdentity = "", hybridDeviceToolsEnabled = false, hybridDeviceCapabilities = emptySet(),
                hostDisplayName = null, hostModels = emptyList(), hostDefaultModelName = null,
                hostWorkspaceListing = null, hostWorkspaceLoading = false, hostWorkspaceSwitching = false,
                hostWorkspaceError = null, hostModelSwitching = false,
            )
        }
        for (session in runRegistry.sessionsForHost(address, pin)) {
            session.observer.reset()
            session.taskObservation.reset()
            session.configuration = null
            session.state.update(::disconnected)
        }
        displayedState.update(::disconnected)
    }

    private var modelSelectionGeneration = 0L
    private val hostSettingsOwnership = HostSettingsOwnership()

    private suspend fun resolveBoundHost(binding: com.nola.domain.model.ExecutionHostBinding): WebAgentProvider.Config =
        requireNotNull(findBoundHost(binding)) { context.getString(R.string.chat_error_web_host_not_configured) }

    private suspend fun findBoundHost(binding: com.nola.domain.model.ExecutionHostBinding): WebAgentProvider.Config? {
        com.nola.data.repository.validateExecutionHostBinding(binding)
        val activeHost = prefs.webHostConfiguration()
        if (activeHost != null && binding.baseURL == activeHost.address && binding.tlsCertificateSHA256.orEmpty() == activeHost.pin) {
            return buildHostConfig(activeHost)
        }
        val matchingSaved = prefs.listSavedWebHosts().firstNotNullOfOrNull { saved ->
            prefs.savedWebHostConfiguration(saved.id)?.takeIf {
                binding.baseURL == it.address && binding.tlsCertificateSHA256.orEmpty() == it.pin
            }
        }
        return matchingSaved?.let { buildHostConfig(it) }
    }

    /** A chat has no settings of its own for a model that its Bot, another device or a backup chose. */
    private suspend fun modelSettings(model: ModelInfo): ModelParameters =
        if (model.source == ModelInfo.ModelSource.Local) {
            val window = deviceModelStore.installedModels().firstOrNull { it.id == model.id }?.contextWindow ?: 4096
            modelParamsStore.loadLocalParameters(model.id, window)
        } else modelParamsStore.loadParameters(model.parameterProfileId)

    fun setModel(model: ModelInfo) {
        if (preparingExpertPicker.value) return
        val requestedConversationId = _uiState.value.conversationId
        if (requestedConversationId != null && requestedConversationId == continuity.currentOwner.value) return
        val expectedRevision = _uiState.value.configurationRevision
        val requestedDraftOwner = composerDrafts.ownerKey(requestedConversationId)
        val generation = ++modelSelectionGeneration
        launchCancellable(onError = { error ->
            updateChat {
                if (generation == modelSelectionGeneration && it.conversationId == requestedConversationId) {
                    it.copy(error = error.localizedMessage ?: context.getString(R.string.models_error_model_unavailable))
                } else it
            }
        }) {
            fun current() = generation == modelSelectionGeneration && _uiState.value.conversationId == requestedConversationId &&
                composerDrafts.ownerKey(requestedConversationId) == requestedDraftOwner
            if (model.source != ModelInfo.ModelSource.WebHost) com.nola.data.repository.conversationModelIdentity(model)
            var hostConfiguration: WebAgentProvider.Config? = null
            val settings = modelSettings(model)
            val params = requestedConversationId?.let { conversationRepo.modelParameters(it, model, settings) } ?: settings
            if (!current()) return@launchCancellable
            when (model.source) {
                ModelInfo.ModelSource.Local -> if ((localLlamaProvider.state.value as? LocalModelRuntimeState.Ready)?.modelId != model.id) {
                    val record = deviceModelStore.installedModels().firstOrNull { it.id == model.id }
                    if (record == null) {
                        updateChat { it.copy(error = context.getString(R.string.models_error_model_unavailable)) }
                        return@launchCancellable
                    }
                    val localParams = modelParamsStore.loadLocalParameters(model.id, record.contextWindow)
                    localLlamaProvider.start(record, localParams)
                    if (!current()) return@launchCancellable
                }
                ModelInfo.ModelSource.Cloud -> {
                    val config = modelRepo.getApiModelConfigFor(model)
                    if (!current()) return@launchCancellable
                    if (config == null) { updateChat { it.copy(error = context.getString(R.string.models_error_configure_endpoint_before_cloud)) }; return@launchCancellable }
                }
                ModelInfo.ModelSource.WebHost -> hostConfiguration = buildHostConfig(requireNotNull(prefs.webHostConfiguration()) {
                    context.getString(R.string.chat_error_web_host_not_configured)
                })
            }
            if (!current()) return@launchCancellable
            val binding = hostConfiguration?.let { com.nola.domain.model.ExecutionHostBinding(it.hostBaseUrl, it.pinnedCertificateSha256.takeIf(String::isNotBlank)) }
                ?.also { com.nola.data.repository.validateExecutionHostBinding(it) }
            val committed = requestedConversationId?.let {
                if (binding != null) conversationRepo.selectHost(it, binding, params, expectedRevision)
                else conversationRepo.selectModel(it, model, params, expectedRevision)
            }
            if (!current()) return@launchCancellable
            val generationOverride = requestedConversationId?.let { id ->
                com.nola.domain.model.ConversationGenerationOverride.modelKeyOrNull(model)?.let { conversationRepo.getConversation(id)?.generationOverrides?.get(it) }
            } ?: com.nola.domain.model.ConversationGenerationOverride()
            if (!current()) return@launchCancellable
            updateChat {
                it.copy(
                    currentModel = if (committed != null) committed.selectedModelInfo else model,
                    configurationRevision = committed?.configurationRevision ?: 0, executionHostBinding = binding,
                    hostWorkspaceRoot = it.hostWorkspaceRoot.takeIf { _ -> binding != null && binding == it.executionHostBinding },
                    hostWorkspaceIsScratch = it.hostWorkspaceIsScratch && binding != null && binding == it.executionHostBinding,
                    hostWorkspaceListing = null, hostWorkspaceError = null, hostWorkspaceLoading = false,
                    hostWorkspaceSwitching = false, hostModelSwitching = false, v2WorkspaceReview = null,
                    currentParameters = params, generationOverride = generationOverride,
                    contextMaxTokens = generationOverride.applyingTo(params).maxContextTokens,
                    error = if (committed != null && committed.selectedModelInfo == null) context.getString(R.string.chat_model_unavailable) else null,
                )
            }
            if (requestedConversationId == null) {
                composerDrafts.savePendingConfiguration(requestedDraftOwner, ConversationDraftRepository.Configuration(model, params, hostBinding = binding))
            } else {
                syncConversationControlState(requestedConversationId,
                    if (model.source == ModelInfo.ModelSource.WebHost) com.nola.data.local.ConversationControlPatch(clearModelOverride = true)
                    else com.nola.data.local.ConversationControlPatch(modelOverride = model.selectionId))
            }
            if (hostConfiguration != null && current()) { webAgentProvider.config = hostConfiguration; refreshHostAgentSettings(requestedConversationId, generation) }
        }
    }

    suspend fun saveResponseStyle(style: String?) {
        com.nola.domain.model.requireValidPromptResponseStyle(style)
        val conversationId = _uiState.value.conversationId
        val committedRevision = if (conversationId != null) conversationRepo.updateResponseStyle(conversationId, style) else null
        updateChat { current ->
            if (current.conversationId == conversationId) current.copy(
                responseStyleOverride = style,
                configurationRevision = committedRevision?.let { maxOf(current.configurationRevision, it) } ?: current.configurationRevision,
            ) else current
        }
    }

    suspend fun setAutoCompactPercent(percent: Int) {
        memoryProfileDataStore.saveAutoCompactTriggerPercent(percent)
        updateChat { it.copy(autoCompactTriggerPercent = percent) }
    }

    private var parameterEditorOwner: Pair<String?, ModelInfo>? = null
    private var parameterEditorBaseline: ModelParameters? = null
    private var parameterEditorDraftOwner: String? = null
    private var parameterEditorRevision: Long = 0

    private val _savingReasoningPreference = MutableStateFlow(false)
    val savingReasoningPreference = _savingReasoningPreference.asStateFlow()

    fun reasoningEfforts(model: ModelInfo): List<String> {
        if (model.source == ModelInfo.ModelSource.WebHost) {
            val state = _uiState.value
            val backend = state.executionBackends.firstOrNull { it.id == state.currentExecutionBackend }
            if (state.currentExecutionBackend != "nola") {
                val activeExtModel = backend?.models?.firstOrNull { it.id == state.activeHostModelOverride }
                    ?: backend?.models?.firstOrNull { it.id == backend.defaultModelId }
                    ?: backend?.models?.firstOrNull()
                return activeExtModel?.reasoningEfforts.orEmpty()
            }
            return listOf("automatic", "low", "medium", "high")
        }
        if (model.source != ModelInfo.ModelSource.Cloud) return emptyList()
        return runCatching { modelParamsStore.parameterSnapshot(model.parameterProfileId).reasoningEfforts }.getOrDefault(emptyList())
    }

    fun selectReasoningPreference(preference: String) {
        val state = _uiState.value; val model = state.currentModel ?: return
        val allowedEfforts = buildSet {
            add("automatic"); addAll(state.availableReasoningEfforts)
            state.executionBackends.firstOrNull { it.id == state.currentExecutionBackend }?.models?.forEach { addAll(it.reasoningEfforts) }
        }
        if (_savingReasoningPreference.value || state.processingState.blocksInput || preference !in allowedEfforts || !beginParameterEditing()) return
        _savingReasoningPreference.value = true
        viewModelScope.launch {
            try {
                val updated = if (preference in setOf("concise", "balanced", "detailed")) state.currentParameters.copy(reasoningPreference = null, reasoningTier = preference)
                else state.currentParameters.copy(reasoningPreference = preference, reasoningTier = null)
                saveModelParameters(updated)
            } catch (c: CancellationException) { throw c }
            catch (_: Exception) {
                if (_uiState.value.conversationId == state.conversationId && _uiState.value.currentModel == model)
                    updateChat { it.copy(error = context.getString(R.string.chat_save_failed)) }
            } finally { _savingReasoningPreference.value = false }
        }
    }

    fun beginParameterEditing(): Boolean {
        if (preparingExpertPicker.value) return false
        val state = _uiState.value; val model = state.currentModel ?: return false
        parameterEditorOwner = state.conversationId to model; parameterEditorBaseline = state.currentParameters
        parameterEditorDraftOwner = composerDrafts.ownerKey(state.conversationId); parameterEditorRevision = state.configurationRevision
        return true
    }

    suspend fun saveModelParameters(params: ModelParameters) {
        val owner = checkNotNull(parameterEditorOwner); val draftOwner = parameterEditorDraftOwner
        if (owner.first == null && draftOwner != composerDrafts.ownerKey(null)) return
        val committed = owner.first?.let { conversationRepo.saveModelParameters(it, owner.second, params, parameterEditorBaseline, parameterEditorRevision) }
        if (parameterEditorOwner != owner || _uiState.value.conversationId != owner.first || _uiState.value.currentModel != owner.second) return
        updateChat {
            it.copy(currentParameters = params, configurationRevision = committed?.configurationRevision ?: 0,
                generationOverride = com.nola.domain.model.ConversationGenerationOverride(), contextMaxTokens = params.maxContextTokens, error = null)
        }
        if (owner.first == null && draftOwner != null) {
            composerDrafts.savePendingConfiguration(draftOwner, ConversationDraftRepository.Configuration(owner.second, params, hostBinding = _uiState.value.executionHostBinding))
        } else if (owner.first != null) {
            val eff = canonicalRuntimeReasoningEffort(params)
            syncConversationControlState(owner.first, if (eff.isNullOrBlank()) com.nola.data.local.ConversationControlPatch(clearReasoningEffort = true)
            else com.nola.data.local.ConversationControlPatch(reasoningEffort = eff))
        }
    }

    private fun applyRuntimeReasoningEffort(base: ModelParameters, rawEffort: String?, availableEfforts: List<String> = emptyList()): ModelParameters {
        val normalized = rawEffort?.trim()?.lowercase()?.takeIf { it.isNotEmpty() } ?: return base
        if (normalized == "automatic" || normalized == "auto") return base.copy(reasoningPreference = null, reasoningTier = null)
        val tierToEffort = mapOf("concise" to "low", "balanced" to "medium", "detailed" to "high")
        val effortToTier = mapOf("none" to "concise", "minimal" to "concise", "low" to "concise", "medium" to "balanced", "high" to "detailed", "xhigh" to "detailed", "max" to "detailed")
        val availableLower = availableEfforts.mapTo(mutableSetOf()) { it.lowercase() }
        val prefersBudgetTiers = availableLower.any { it in tierToEffort } && availableLower.none { it in effortToTier }
        val prefersCanonicalEfforts = availableLower.any { it in effortToTier } && availableLower.none { it in tierToEffort }
        return when {
            normalized in tierToEffort -> if (prefersCanonicalEfforts) base.copy(reasoningPreference = tierToEffort.getValue(normalized), reasoningTier = null)
                else base.copy(reasoningPreference = null, reasoningTier = normalized)
            normalized in effortToTier && prefersBudgetTiers && normalized !in availableLower -> base.copy(reasoningPreference = null, reasoningTier = effortToTier.getValue(normalized))
            else -> base.copy(reasoningPreference = normalized, reasoningTier = null)
        }
    }

    private fun canonicalRuntimeReasoningEffort(params: ModelParameters): String? {
        val raw = params.reasoningPreference?.trim()?.lowercase()?.takeUnless { it.isEmpty() || it == "automatic" || it == "auto" }
            ?: params.reasoningTier?.trim()?.lowercase()?.takeIf { it.isNotEmpty() } ?: return null
        return when (raw) { "concise" -> "low"; "balanced" -> "medium"; "detailed" -> "high"; else -> raw }
    }

    suspend fun saveGenerationOverride(value: com.nola.domain.model.ConversationGenerationOverride) {
        value.validate()
        val state = _uiState.value
        val conversationId = checkNotNull(state.conversationId) { context.getString(R.string.chat_error_select_conversation_first) }
        val model = checkNotNull(state.currentModel) { context.getString(R.string.chat_error_select_model_first) }
        require(model.source != ModelInfo.ModelSource.WebHost) { "Host model settings are managed by the host" }
        val committedRevision = conversationRepo.updateGenerationOverride(conversationId, model, value)
        updateChat { cur ->
            if (cur.conversationId == conversationId && cur.currentModel == model) {
                val limit = value.applyingTo(cur.currentParameters).maxContextTokens
                cur.copy(
                    generationOverride = value, configurationRevision = maxOf(cur.configurationRevision, committedRevision),
                    contextMaxTokens = limit, contextUsage = (cur.contextTokens.toFloat() / limit).coerceIn(0f, 1f),
                    contextUsageDetail = cur.contextUsageDetail?.copy(maxTokens = limit, usagePercent = cur.contextUsageDetail.totalTokens.toFloat() / limit * 100f),
                    error = null,
                )
            } else cur
        }
    }

    suspend fun saveMemoryProfile() {
        val state = _uiState.value
        val profile = memoryEditorSnapshot ?: memoryProfileDataStore.getSnapshot()
        val committed = memoryProfileDataStore.saveMemoryText(profile.copy(
            longTermMemory = state.longTermMemory.split("\n").filter { it.isNotBlank() },
            userPreferences = state.userPreferences.split("\n").filter { it.isNotBlank() },
        ))
        memoryEditorSnapshot = committed
        updateChat { cur ->
            cur.copy(
                longTermMemory = if (cur.longTermMemory == state.longTermMemory) committed.longTermMemory.joinToString("\n") else cur.longTermMemory,
                userPreferences = if (cur.userPreferences == state.userPreferences) committed.userPreferences.joinToString("\n") else cur.userPreferences,
            )
        }
    }

    private fun ChatUiState.withoutHostCapabilities() = copy(
        hostOnline = false, hostConnectionErrorRes = null, hostUploadedSkills = emptyList(), hostUploadedDocuments = emptyList(), hostMcpServers = emptyList(),
        hostComputerUseStatus = null, hostNativeBrowserStatus = null, executionBackends = emptyList(),
        dataSources = buildDataSources(uploadedDocuments = uploadedDocuments, mcpServers = mcpServers, customDataSources = customDataSources),
    )

    /** Recheck the selected host without replaying a message or queue mutation. */
    internal suspend fun reconnectHost(expected: ChatUiState) {
        val id = expected.conversationId
        val generation = modelSelectionGeneration
        fun sameSelection(): Boolean {
            val current = _uiState.value
            return generation == modelSelectionGeneration && current.conversationId == id &&
                current.currentModel == expected.currentModel && current.currentModel?.source == ModelInfo.ModelSource.WebHost &&
                current.pairedHostIdentity == expected.pairedHostIdentity
        }
        if (!sameSelection()) return
        refreshHostAgentSettings(id, generation, retrying = true)
        if (!sameSelection() || _uiState.value.hostOnline != true) return
        val gone = setOf(R.string.models_error_host_unreachable, R.string.models_error_host_timeout).map(context::getString)
        fun answered(state: ChatUiState) = if (state.error in gone) state.copy(error = null, hostOnline = true) else state
        updateChat(::answered)
        if (id == null) return
        runRegistry.find(composerDrafts.ownerKey(id))?.let { refreshQueue(it, id) }
        if (sameSelection() && _uiState.value.processingState == ProcessingState.AwaitingRecovery) recheckHostTurn(id)
    }

    /** What to say when a request failed. If the computer did not answer, ask it once more
     * in the background, so the page does not go on showing it as online. */
    private fun hostFailureText(failure: Throwable): String? {
        val state = _uiState.value
        if (state.currentModel?.source != ModelInfo.ModelSource.WebHost ||
            !com.nola.data.remote.api.AndroidHostReadGate.isOfflineException(failure)) return failure.message
        val generation = modelSelectionGeneration
        executionScope.launch { refreshHostAgentSettings(state.conversationId, generation, retrying = true) }
        return com.nola.ui.screen.models.webHostConnectionMessage(context, failure)
    }

    private suspend fun refreshHostAgentSettings(conversationId: String?, selectionGeneration: Long, retrying: Boolean = false) {
        val configuredHost = webAgentProvider.config ?: return
        if (selectionGeneration != modelSelectionGeneration || _uiState.value.conversationId != conversationId) return
        val request = hostSettingsOwnership.begin(conversationId, selectionGeneration, configuredHost)
        fun current() = hostSettingsOwnership.accepts(request, _uiState.value.conversationId, modelSelectionGeneration, webAgentProvider.config)
        // Keep a confirmed connection visible during routine refreshes. A new
        // selection must not report a failed connection before the reply.
        if (!retrying) updateChat { if (it.hostOnline == false) it.copy(hostOnline = null, hostConnectionErrorRes = null) else it }
        try {
            val settings = checkNotNull(
                com.nola.data.remote.api.AndroidHostReadGate.read(request.configuration.hostBaseUrl, retry = retrying) {
                    webAgentProvider.fetchHostAgentSettings(request.configuration)
                }
            )
            if (!current()) return
            if (settings.hostIdentity?.permissionProtocolVersion != HOST_PERMISSION_PROTOCOL_VERSION) {
                updateChat { it.withoutHostCapabilities().copy(hostConnectionErrorRes = R.string.chat_error_host_permission_protocol) }
                return
            }
            val identity = settings.hostIdentity?.id?.trim()?.takeIf { it.isNotEmpty() }
            if (identity != null) {
                val ownerHost = continuity.ownerHostId(conversationId)
                val trusted = if (ownerHost != null) {
                    // Browsing a saved computer must neither activate it globally nor
                    // carry another computer's device grants into this conversation.
                    ownerHost == identity && identity == configuredHost.expectedHostId &&
                        prefs.listSavedWebHosts().any { it.identity == identity &&
                            it.address == configuredHost.hostBaseUrl && it.pin == configuredHost.pinnedCertificateSha256 }
                } else prefs.trustWebHostIdentity(configuredHost.hostBaseUrl, identity)
                if (!current()) return
                if (!trusted) {
                    updateChat { it.withoutHostCapabilities().copy(hostConnectionErrorRes = R.string.chat_error_host_identity_changed) }
                    return
                }
            }
            val hostSkills = settings.uploadedSkills.orEmpty().filter { it.resolvedContent.isNotBlank() }.map {
                UploadedContent(name = it.name.ifBlank { context.getString(R.string.chat_host_skill_default_name) }, content = it.resolvedContent, kind = it.kind, enabled = it.enabled,
                    description = it.description, version = it.version, requiredTools = it.requiredTools, validationSteps = it.validationSteps)
            }
            val hostDocuments = settings.uploadedDocuments.orEmpty().filter { it.resolvedContent.isNotBlank() }.map {
                UploadedContent(name = it.name.ifBlank { context.getString(R.string.chat_host_document_default_name) }, content = it.resolvedContent, kind = it.kind, enabled = it.enabled)
            }
            val hostMcpServers = settings.mcpServers.orEmpty().filter { it.resolvedName.isNotBlank() }.map {
                McpServerConfig(name = it.resolvedName.ifBlank { context.getString(R.string.chat_host_mcp_default_name) }, url = it.resolvedUrl, enabled = it.enabled,
                    serverId = it.serverId ?: it.resolvedName, availability = it.availability, protocolVersion = it.protocolVersion,
                    tools = it.tools.keys.sorted(), resources = it.resources.keys.sorted(),
                    resourceTemplates = it.resourceTemplates.keys.sorted(), prompts = it.prompts.keys.sorted())
            }
            val computerUse = settings.computerUse?.let { s ->
                HostComputerUseStatus(s.featureEnabled, s.tokenConfigured, s.connected,
                    s.hosts.orEmpty().map { HostComputerUseHost(it.hostId, it.capabilities.orEmpty(), it.lastSeenAgeSec) }, s.tools.orEmpty())
            }
            val nativeBrowser = settings.nativeBrowser?.let { s ->
                HostNativeBrowserStatus(s.tokenConfigured, s.connected, s.structuredSearch,
                    s.hosts.orEmpty().map { HostNativeBrowserHost(it.hostId, it.capabilities.orEmpty(), it.lastSeenAgeSec) }, s.pendingCommands, s.inFlightCommands)
            }
            if (!current()) return
            val activeProfile = runCatching { prefs.listSavedWebHosts() }.getOrDefault(emptyList()).firstOrNull {
                it.identity.isNotBlank() && it.identity == (identity ?: configuredHost.expectedHostId) &&
                    it.address == configuredHost.hostBaseUrl && it.pin == configuredHost.pinnedCertificateSha256
            }
            if (!current()) return
            if (identity != null) webAgentProvider.config = configuredHost.copy(expectedHostId = identity)
            val resolvedHostName = activeProfile?.alias ?: settings.hostIdentity.reportedNameFor(configuredHost.expectedHostId)
                ?: activeProfile?.computerName ?: com.nola.data.local.datastore.defaultWebHostDisplayName(configuredHost.hostBaseUrl)
            val defaultProfileId = settings.defaultChatModelResolution?.profileId?.takeIf(String::isNotBlank)
            fun com.nola.data.remote.dto.HostModelProfileDto.label() = displayName.ifBlank { modelName.ifBlank { profileId } }
            val resolvedDefaultModel = settings.modelProfiles.firstOrNull { defaultProfileId != null && it.profileId == defaultProfileId }?.label()
                ?: settings.agentLlmModel?.takeIf(String::isNotBlank) ?: settings.modelProfiles.firstOrNull()?.label()
            val grants = prefs.hostDeviceGrants.first().takeIf { it.identity.isNotBlank() && it.identity == configuredHost.expectedHostId }
            if (!current()) return
            updateChat {
                it.copy(
                    pairedHostIdentity = identity ?: configuredHost.expectedHostId, hostDisplayName = resolvedHostName, hostOnline = true, hostConnectionErrorRes = null,
                    hybridDeviceToolsEnabled = grants?.enabled == true, hybridDeviceCapabilities = grants?.capabilities.orEmpty(),
                    hostModels = settings.modelProfiles, hostDefaultModelName = resolvedDefaultModel, hostUploadedSkills = hostSkills,
                    hostUploadedDocuments = hostDocuments, hostMcpServers = hostMcpServers, hostComputerUseStatus = computerUse,
                    hostNativeBrowserStatus = nativeBrowser, executionBackends = settings.executionBackends,
                    hostWorkspaceRoot = if (conversationId == null) settings.workspaceRoot?.takeIf(String::isNotBlank)
                        ?: settings.defaultWorkspaceDir else it.hostWorkspaceRoot,
                    hostWorkspaceIsScratch = if (conversationId == null || it.hostWorkspaceRoot == settings.defaultWorkspaceDir)
                        settings.isScratchWorkspace else it.hostWorkspaceIsScratch,
                    dataSources = buildDataSources(it.uploadedDocuments, hostDocuments, it.mcpServers, hostMcpServers),
                )
            }
        } catch (error: Exception) {
            if (error is CancellationException) throw error
            if (!current()) return
            val status = (error as? com.nola.data.remote.api.WebHostStatusException)?.statusCode
            Log.w("ChatViewModel", "Host settings unavailable (${error.javaClass.simpleName}, status=${status ?: "-"})")
            updateChat { it.withoutHostCapabilities() }
        } finally {
            // A cancelled or replaced configuration cannot leave a pending
            // indicator behind or clear the result of a newer request.
            if (hostSettingsOwnership.isLatest(request)) updateChat {
                if (it.conversationId == conversationId && it.hostOnline == null) it.withoutHostCapabilities() else it
            }
        }
    }

    fun updateSessionMemory(memory: String) {
        val prev = _uiState.value.sessionMemory; updateChat { it.copy(sessionMemory = memory) }
        val convId = _uiState.value.conversationId ?: return
        launchCancellable(onError = { e -> updateConversationState(convId) { c -> c.copy(sessionMemory = if (c.sessionMemory == memory) prev else c.sessionMemory, error = e.userMessage(R.string.chat_save_failed)) } }) {
            conversationRepo.updateSessionMemory(convId, memory)
        }
    }

    fun selectExecutionBackend(backendId: String) {
        val state = _uiState.value
        if (state.conversationId != null && state.conversationId == continuity.currentOwner.value) return
        val backend = state.executionBackends.firstOrNull { it.id == backendId }?.takeIf { it.availability == "available" } ?: return
        val convId = state.conversationId
        val prev = state.currentExecutionBackend
        val prevOverride = state.activeHostModelOverride
        updateChat { it.copy(currentExecutionBackend = backendId, activeHostModelOverride = null) }
        if (convId == null) return
        launchCancellable(onError = { e -> updateConversationState(convId) { c -> c.copy(currentExecutionBackend = if (c.currentExecutionBackend == backendId) prev else c.currentExecutionBackend, activeHostModelOverride = if (c.activeHostModelOverride == null) prevOverride else c.activeHostModelOverride, error = e.userMessage(R.string.chat_save_failed)) } }) {
            val conv = conversationRepo.getConversation(convId) ?: return@launchCancellable
            val rev = conversationRepo.updateExecutionBackend(convId, backendId, conv.externalExecutionSessions)
            syncConversationControlState(
                convId,
                com.nola.data.local.ConversationControlPatch(
                    clearModelOverride = prevOverride != null,
                    executionBackend = backendId,
                ),
            )
            updateConversationState(convId) { it.copy(configurationRevision = maxOf(it.configurationRevision, rev)) }
            loadConversations()
        }
    }

    suspend fun updateConversationKnowledge(knowledgePoints: String, wiki: String) {
        val prevK = _uiState.value.knowledgePoints; val prevW = _uiState.value.conversationWiki
        updateChat { it.copy(knowledgePoints = knowledgePoints, conversationWiki = wiki) }
        val convId = _uiState.value.conversationId ?: return
        runCancellable {
            val rev = conversationRepo.updateKnowledge(convId, knowledgePoints, wiki)
            updateConversationState(convId) { it.copy(configurationRevision = maxOf(it.configurationRevision, rev)) }
        }.onFailure { e ->
            updateConversationState(convId) { c ->
                c.copy(knowledgePoints = if (c.knowledgePoints == knowledgePoints) prevK else c.knowledgePoints,
                    conversationWiki = if (c.conversationWiki == wiki) prevW else c.conversationWiki, error = e.userMessage(R.string.chat_save_failed))
            }
            throw e
        }
    }

    fun updateLongTermMemory(memory: String) { updateChat { it.copy(longTermMemory = memory) } }
    fun updateUserPreferences(prefs: String) { updateChat { it.copy(userPreferences = prefs) } }
    fun toggleSkill(skill: UploadedContent, enabled: Boolean) = mutateSkillActivation(skill, false) { memoryProfileDataStore.setSkillEnabled(it, enabled) }
    fun deleteSkill(skill: UploadedContent) = mutateSkillActivation(skill, true) { memoryProfileDataStore.deleteSkill(it) }

    private val skillMutationMutex = kotlinx.coroutines.sync.Mutex()

    private fun mutateSkillActivation(skill: UploadedContent, deleting: Boolean, operation: suspend (com.nola.data.local.AndroidApplicationRuntime.SkillEditorSnapshot) -> Unit) {
        launchCancellable {
            skillMutationMutex.withLock {
                val access = com.nola.core.AndroidManagedResourceAccess.project(skill, memoryProfileDataStore.getOrCreateResourcePrincipalId())
                check(if (deleting) access.canDelete else access.canEditContent) { "Skill operation is not permitted" }
                operation(memoryProfileDataStore.skillEditor(skill))
                val committed = memoryProfileDataStore.skills()
                updateChat { it.copy(uploadedSkills = committed, error = null) }
            }
        }
    }

    suspend fun saveSkill(original: UploadedContent?, name: String, description: String, content: String) = skillMutationMutex.withLock {
        require(name.isNotBlank() && content.isNotBlank())
        val principal = memoryProfileDataStore.getOrCreateResourcePrincipalId()
        if (original != null) check(com.nola.core.AndroidManagedResourceAccess.project(original, principal).canEditContent)
        val edited = (original ?: UploadedContent(name = name.trim(), description = description.trim(), content = content,
            resourceId = UUID.randomUUID().toString(), accessOwnerId = principal)).copy(name = name.trim(), description = description.trim(), content = content)
        memoryProfileDataStore.saveSkill(original?.let(memoryProfileDataStore::skillEditor), edited)
        val committed = memoryProfileDataStore.skills()
        updateChat { it.copy(uploadedSkills = committed, error = null) }
    }

    fun refreshDataSourceCatalog() {
        val owner = composerDrafts.ownerKey(displayedState.value.conversationId)
        viewModelScope.launch {
            healthConnectionState = readHealthConnectionState()
            val profile = chatRepo.getMemoryProfile()
            if (displayedState.value.executionHostBinding == null && displayedState.value.currentModel?.source != ModelInfo.ModelSource.WebHost) {
                runCancellable { conversationAccessSources(owner) }.onFailure { f ->
                    updateChat { s -> if (composerDrafts.ownerKey(s.conversationId) == owner) s.copy(selectedDataSourceIds = emptyList(), selectableSourceIds = emptySet(), error = f.localizedMessage) else s }
                }
            }
            updateChat { s ->
                s.copy(mcpServers = profile.mcpServers, customDataSources = profile.customDataSources,
                    dataSources = buildDataSources(s.uploadedDocuments, s.hostUploadedDocuments, profile.mcpServers, s.hostMcpServers, profile.customDataSources))
            }
        }
    }

    private suspend fun resolveActiveHostConfig(state: ChatUiState): WebAgentProvider.Config? = withContext(Dispatchers.IO) {
        state.executionHostBinding?.let { resolveBoundHost(it) } ?: remoteObservationConfiguration ?: webAgentProvider.config
    }

    private fun Throwable.userMessage(fallbackRes: Int): String = localizedMessage ?: message ?: context.getString(fallbackRes)

    suspend fun compactNow() {
        val state = _uiState.value
        if (state.processingState.blocksInput) return
        val convId = state.conversationId ?: return
        val isRemote = state.currentModel?.source == ModelInfo.ModelSource.WebHost || state.executionHostBinding != null
        runCancellable {
            val result = withContext(Dispatchers.IO) {
                if (isRemote) webAgentProvider.v2CompactConversation(state.v2SessionId ?: convId, resolveActiveHostConfig(state) ?: error(context.getString(R.string.chat_error_web_host_not_configured)))
                else applicationRuntime.v2CompactConversation(convId)
            }
            val summary = context.compactionLabel(
                result["tokens_before"]?.jsonPrimitive?.contentOrNull,
                result["tokens_after"]?.jsonPrimitive?.contentOrNull,
                result["summary"]?.jsonPrimitive?.contentOrNull,
            )
            updateChat { it.copy(v2CompactionSummary = summary, error = null) }
            reloadContextState()
        }.onFailure { e -> updateChat { it.copy(error = e.userMessage(R.string.chat_v2_context_compaction_failed)) } }
    }

    fun dismissV2CompactionSummary() { updateChat { it.copy(v2CompactionSummary = null) } }

    fun branchConversation() {
        val state = _uiState.value
        if (state.processingState.blocksInput) return
        val convId = state.conversationId ?: return
        val isRemote = state.currentModel?.source == ModelInfo.ModelSource.WebHost || state.executionHostBinding != null
        launchCancellable(onError = { e -> updateChat { it.copy(error = e.userMessage(R.string.chat_v2_branch_failed)) } }) {
            if (isRemote) {
                val cfg = resolveActiveHostConfig(state) ?: error(context.getString(R.string.chat_error_web_host_not_configured))
                val result = withContext(Dispatchers.IO) { webAgentProvider.v2BranchConversation(state.v2SessionId?.takeIf(String::isNotBlank) ?: convId, cfg) }
                val branchedObj = result["conversation"] as? JsonObject
                val branchedRemoteId = branchedObj?.optNonBlank("id") ?: result.optNonBlank("conversationId", "id") ?: error("WebHost returned no branched conversation ID")
                openHostCopy(state, convId, cfg.expectedHostId, branchedRemoteId, branchedObj?.optNonBlank("title"))
            } else {
                val result = withContext(Dispatchers.IO) { applicationRuntime.v2BranchConversation(convId) }
                val newId = result.optNonBlank("id", "conversation_id") ?: (result["conversation"] as? JsonObject)?.optNonBlank("id")
                loadConversations(); if (newId != null) loadConversation(newId)
            }
        }
    }

    /** Opens the copy that a `/fork` command made. */
    fun openForkedConversation(copyId: String) {
        val state = _uiState.value
        val convId = state.conversationId ?: return
        launchCancellable(onError = { e -> updateChat { it.copy(error = e.userMessage(R.string.chat_v2_branch_failed)) } }) {
            val host = commandHost(convId, state.v2SessionId)
            if (host != null) openHostCopy(state, convId, host.config.expectedHostId, copyId, null)
            else { loadConversations(); loadConversation(copyId) }
        }
    }

    private suspend fun openHostCopy(state: ChatUiState, sourceId: String, hostId: String, copyId: String, copyTitle: String?) {
        val sourceTitle = conversationCatalog.value?.firstOrNull { it.id == sourceId }?.title?.takeIf(String::isNotBlank) ?: "Chat"
        val localCopy = withContext(Dispatchers.IO) { conversationRepo.createConversation(
            title = copyTitle ?: context.getString(R.string.chat_conversation_copy_title, sourceTitle),
            modelInfo = state.currentModel, parameters = state.currentParameters, hostBinding = state.executionHostBinding,
        ) }
        rememberHostSession(hostId, localCopy.id, copyId)
        loadConversations(); loadConversation(localCopy.id)
    }

    private var workspaceRead = 0L
    private var directoryRead = 0L
    private var reviewRead = 0L

    /** Never substitute a host-wide default for an existing conversation's folder. */
    internal suspend fun refreshHostWorkspace(target: HostConversationTarget) {
        if (target.owner.isNullOrBlank() || target.hostId.isBlank() || target.binding == null) return
        val generation = modelSelectionGeneration
        val request = ++workspaceRead
        val folder = try {
            conversationProject(target).folder?.takeIf(String::isNotBlank)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            if (request == workspaceRead && modelSelectionGeneration == generation &&
                HostConversationTarget(_uiState.value) == target && _uiState.value.hostWorkspaceRoot == null) {
                updateChat { it.copy(hostWorkspaceError = context.getString(R.string.host_workspace_load_failed)) }
            }
            return
        }
        // A computer reports a folder for every chat it knows. No answer never replaces a known one.
        if (folder == null || request != workspaceRead || modelSelectionGeneration != generation) return
        updateChat {
            if (HostConversationTarget(it) != target || it.hostWorkspaceSwitching || it.hostWorkspaceRoot == folder) it
            else it.copy(
                hostWorkspaceRoot = folder,
                hostWorkspaceIsScratch = folder == it.hostWorkspaceListing?.defaultWorkspaceDir &&
                    it.hostWorkspaceListing.isScratchWorkspace,
            )
        }
    }

    private fun launchHostAction(
        state: ChatUiState, onStart: (ChatUiState) -> ChatUiState, onError: (ChatUiState, String) -> ChatUiState,
        fallbackErrorRes: Int, stillRequested: () -> Boolean = { true },
        action: suspend (WebAgentProvider.Config, () -> Boolean) -> Unit,
    ) {
        val target = HostConversationTarget(state)
        val generation = modelSelectionGeneration
        fun current() = generation == modelSelectionGeneration && stillRequested() &&
            target == HostConversationTarget(_uiState.value)
        updateChat(onStart)
        launchCancellable(onError = { error ->
            if (current()) {
                val message = (error as? com.nola.data.remote.api.WebHostStatusException)
                    ?.canonicalError?.userMessage?.takeIf(String::isNotBlank) ?: context.getString(fallbackErrorRes)
                updateChat { onError(it, message) }
            }
        }) {
            val cfg = resolveActiveHostConfig(state)
            if (!current()) return@launchCancellable
            if (cfg == null) {
                updateChat { onError(it, context.getString(R.string.chat_v2_workspace_review_host_required)) }
                return@launchCancellable
            }
            action(cfg, ::current)
        }
    }

    fun openWorkspaceReview() {
        val state = _uiState.value
        if (state.conversationId == null) return
        val request = ++reviewRead
        launchHostAction(state, { it.copy(v2WorkspaceReview = (it.v2WorkspaceReview ?: V2WorkspaceReviewState()).copy(loading = true, error = null)) },
            { it, msg -> it.copy(v2WorkspaceReview = (it.v2WorkspaceReview ?: V2WorkspaceReviewState()).copy(loading = false, error = msg)) },
            R.string.host_workspace_load_failed, stillRequested = { request == reviewRead }) { cfg, current ->
            val id = hostConversationId(HostConversationTarget(state))
            if (!current()) return@launchHostAction
            val raw = withContext(Dispatchers.IO) { webAgentProvider.v2WorkspaceReview(id, cfg) }
            if (current()) updateChat { it.copy(v2WorkspaceReview = parseV2WorkspaceReview(raw)) }
        }
    }

    fun dismissWorkspaceReview() {
        reviewRead++
        updateChat { it.copy(v2WorkspaceReview = null) }
    }

    fun browseHostWorkspaceDirectories(path: String? = null) {
        val state = _uiState.value
        val request = ++directoryRead
        launchHostAction(state, { it.copy(hostWorkspaceLoading = true, hostWorkspaceError = null) },
            { it, msg -> it.copy(hostWorkspaceLoading = false, hostWorkspaceError = msg) },
            R.string.host_workspace_load_failed, stillRequested = { request == directoryRead }) { cfg, current ->
            val listing = withContext(Dispatchers.IO) { webAgentProvider.listWorkspaceDirectories(path = path, configuration = cfg) }
            if (!current()) return@launchHostAction
            updateChat {
                val root = if (it.conversationId == null) listing.defaultWorkspaceDir else it.hostWorkspaceRoot
                it.copy(
                    hostWorkspaceListing = listing, hostWorkspaceLoading = false, hostWorkspaceError = null,
                    hostWorkspaceRoot = root,
                    hostWorkspaceIsScratch = if (root == listing.defaultWorkspaceDir) listing.isScratchWorkspace else it.hostWorkspaceIsScratch,
                )
            }
        }
    }

    fun switchConversationHostWorkspace(workspaceRoot: String, onSuccess: () -> Unit = {}) {
        val state = _uiState.value
        if (state.hostWorkspaceSwitching) return
        if (state.conversationId == null) {
            updateChat { it.copy(hostWorkspaceError = context.getString(R.string.host_workspace_switch_failed)) }
            return
        }
        workspaceRead++
        directoryRead++
        launchHostAction(state, { it.copy(hostWorkspaceLoading = false, hostWorkspaceSwitching = true, hostWorkspaceError = null) },
            { it, msg -> it.copy(hostWorkspaceSwitching = false, hostWorkspaceError = msg) },
            R.string.host_workspace_switch_failed) { cfg, current ->
            val id = hostConversationId(HostConversationTarget(state))
            if (!current()) return@launchHostAction
            val (root, scratch) = withContext(Dispatchers.IO) {
                webAgentProvider.updateConversationWorkspace(id, workspaceRoot, cfg)
            }
            if (!current()) return@launchHostAction
            reviewRead++
            updateChat { it.copy(
                hostWorkspaceRoot = root, hostWorkspaceIsScratch = scratch, hostWorkspaceSwitching = false,
                hostWorkspaceError = null, v2WorkspaceReview = null,
            ) }
            onSuccess()
        }
    }

    fun clearHostWorkspaceError() {
        directoryRead++
        updateChat { it.copy(hostWorkspaceLoading = false, hostWorkspaceError = null) }
    }

    fun switchConversationHostModel(modelOverride: String?, onSuccess: () -> Unit = {}) {
        val state = _uiState.value
        val normalized = modelOverride?.trim()?.takeIf { it.isNotEmpty() }
        val localConvId = state.conversationId
        val cachedV2SessionId = state.v2SessionId?.takeIf { it.isNotBlank() }
        if (localConvId == null && cachedV2SessionId == null) {
            updateChat { it.copy(activeHostModelOverride = normalized, hostModelSwitching = false, hostWorkspaceError = null) }
            onSuccess()
            return
        }
        launchHostAction(
            state = state,
            onStart = { it.copy(hostModelSwitching = true, hostWorkspaceError = null) },
            onError = { current, msg ->
                if (current.conversationId == localConvId) current.copy(hostModelSwitching = false, hostWorkspaceError = msg) else current
            },
            fallbackErrorRes = R.string.host_model_switch_failed,
        ) { cfg, current ->
            val remoteId = cachedV2SessionId ?: localConvId?.let { readHostSession(cfg.expectedHostId, it) } ?: checkNotNull(localConvId)
            if (!current()) return@launchHostAction
            withContext(Dispatchers.IO) { webAgentProvider.updateConversationModelOverride(remoteId, normalized, cfg) }
            syncConversationControlState(
                localConvId,
                if (normalized == null) com.nola.data.local.ConversationControlPatch(clearModelOverride = true)
                else com.nola.data.local.ConversationControlPatch(modelOverride = normalized),
            )
            if (!current()) return@launchHostAction
            updateChat { it.copy(activeHostModelOverride = normalized, hostModelSwitching = false, hostWorkspaceError = null) }
            onSuccess()
        }
    }

    suspend fun truncateAndResendV2Message(message: ConversationMessage, editedText: String): Boolean {
        val state = _uiState.value
        val convId = state.conversationId ?: return false
        val trimmed = editedText.trim()
        val boundaryIndex = state.messages.indexOfFirst { it.id == message.id }
        if (trimmed.isEmpty() || state.processingState.blocksInput || state.executionTeardownPending ||
            message.conversationId != convId || message.role != ChatRole.user || boundaryIndex < 0) return false
        val sourceChanged = context.getString(R.string.chat_edit_source_changed)
        return try {
            val cfg = state.executionHostBinding?.let { resolveBoundHost(it) }
                ?: remoteObservationConfiguration ?: webAgentProvider.config
                ?: error(context.getString(R.string.chat_error_web_host_not_configured))
            val remoteId = readHostSession(cfg.expectedHostId, convId) ?: state.v2SessionId ?: convId
            val history = checkNotNull(webAgentProvider.v2ChatHistory(convId, remoteId, cfg, checkExists = true)) { sourceChanged }
            // The page may show only the latest part of a long chat.
            val earlier = history.messages.size - state.messages.size
            check(!history.active && (earlier == 0 || earlier > 0 && state.hasMoreHistory)) { sourceChanged }
            val shownHistory = history.messages.drop(earlier)
            check(shownHistory.zip(state.messages).all { (remote, shown) -> remote.role == shown.role && remote.text == shown.text }) { sourceChanged }
            val target = shownHistory[boundaryIndex]
            val seq = checkNotNull(target.meta?.get("nola.v2Seq")?.toLongOrNull()) { sourceChanged }
            check(message.meta?.get("nola.v2Seq")?.let { it == seq.toString() && message.id == target.id } != false) { sourceChanged }
            check(_uiState.value.conversationId == convId && !_uiState.value.processingState.blocksInput) { sourceChanged }
            webAgentProvider.v2TruncateConversation(remoteId, seq, cfg)
            if (_uiState.value.conversationId != convId) {
                composerDrafts.forConversation(convId).restoreRetryTextIfEmpty(trimmed)
                return false
            }
            _uiState.update { it.copy(messages = shownHistory.take(boundaryIndex), error = null) }
            sendMessage(trimmed, fromComposer = false).also { accepted ->
                if (!accepted) composerDrafts.forConversation(convId).restoreRetryTextIfEmpty(trimmed)
            }
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            if (_uiState.value.conversationId == convId) {
                _uiState.update { it.copy(error = error.localizedMessage ?: context.getString(R.string.chat_v2_edit_resend_failed)) }
            }
            false
        }
    }

    fun reloadContextState() {
        val convId = _uiState.value.conversationId
        if (convId != null) {
            loadConversation(convId)
        }
    }

    suspend fun searchMemoryForContext(query: String): List<MemorySearchHit> {
        val state = _uiState.value
        val convId = state.conversationId ?: return emptyList()
        val conv = conversationRepo.getConversation(convId) ?: return emptyList()
        val archived = conversationRepo.getArchivedMessages(convId)
        val normalized = query.trim()
        val conversationKnowledge = buildList {
            if (normalized.isNotEmpty() && conv.knowledgePoints.contains(normalized, ignoreCase = true)) {
                add(MemorySearchHit("conversation_knowledge", conv.knowledgePoints.take(600), 1f))
            }
            if (normalized.isNotEmpty() && conv.wiki.contains(normalized, ignoreCase = true)) {
                add(MemorySearchHit("conversation_wiki", conv.wiki.take(600), 1f))
            }
        }
        return conversationKnowledge + contextRepo.searchMemory(
            query,
            conv.sessionMemory,
            conv.compactedMemoryEntries,
            archived
        )
    }

    private val documentMutationMutex = kotlinx.coroutines.sync.Mutex()

    fun deleteDocument(document: UploadedContent) {
        launchCancellable {
            mutateDocuments { documents ->
                val id = requireNotNull(document.resourceId) { "Document identity is missing" }
                require(documents.singleOrNull { it.resourceId == id } == document) { "Reload the document before deleting" }
                documents.filterNot { it.resourceId == id }
            }
        }
    }

    suspend fun addDocument(document: UploadedContent) {
        mutateDocuments { documents ->
            documents + document.copy(resourceId = document.resourceId ?: java.util.UUID.randomUUID().toString())
        }
    }

    private suspend fun mutateDocuments(transform: (List<UploadedContent>) -> List<UploadedContent>) {
        documentMutationMutex.withLock {
            val baseline = documentEditorSnapshot
                ?: throw IllegalStateException(context.getString(R.string.chat_save_failed))
            val committed = withContext(Dispatchers.IO) {
                memoryProfileDataStore.saveDocuments(baseline, transform(baseline.documents))
            }
            documentEditorSnapshot = committed
            updateChat {
                it.copy(
                    uploadedDocuments = committed.documents,
                    error = null,
                    dataSources = buildDataSources(
                        uploadedDocuments = committed.documents,
                        hostUploadedDocuments = it.hostUploadedDocuments,
                        mcpServers = it.mcpServers,
                        hostMcpServers = it.hostMcpServers,
                    ),
                )
            }
        }
    }

    private fun buildDataSources(
        uploadedDocuments: List<UploadedContent> = emptyList(),
        hostUploadedDocuments: List<UploadedContent> = emptyList(),
        mcpServers: List<McpServerConfig> = emptyList(),
        hostMcpServers: List<McpServerConfig> = emptyList(),
        customDataSources: List<CustomDataSourceConfig> = _uiState.value.customDataSources
    ): List<UnifiedDataSource> = DataSourceCatalogBuilder.forChatContext(
        uploadedDocuments = uploadedDocuments,
        hostUploadedDocuments = hostUploadedDocuments,
        mcpServers = mcpServers,
        hostMcpServers = hostMcpServers,
        healthConnectionState = healthConnectionState,
        customDataSources = customDataSources
    )

    private val sourceSelectionMutex = kotlinx.coroutines.sync.Mutex()

    fun setConversationDataSourceEnabled(sourceId: String, enabled: Boolean, requestSourcePermission: suspend () -> Boolean) {
        applyConversationDataSourceOverride(sourceId, enabled, requestSourcePermission)
    }

    fun restoreConversationDataSourceDefault(sourceId: String) {
        applyConversationDataSourceOverride(sourceId, null)
    }

    private fun applyConversationDataSourceOverride(sourceId: String, enabled: Boolean?, requestSourcePermission: (suspend () -> Boolean)? = null) {
        val owner = composerDrafts.ownerKey(displayedState.value.conversationId)
        launchCancellable(onError = { failure ->
            updateChat { state ->
                if (composerDrafts.ownerKey(state.conversationId) == owner)
                    state.copy(error = failure.localizedMessage ?: failure.javaClass.simpleName) else state
            }
        }) {
            conversationAccessSources(owner, sourceId, enabled, requestSourcePermission)
        }
    }

    private suspend fun readHealthConnectionState(): UnifiedDataSourceConnectionState {
        return try {
            when (healthDataSource.availability()) {
                AndroidHealthAvailability.Available -> {
                    if (healthDataSource.hasReadPermission()) {
                        UnifiedDataSourceConnectionState.Ready
                    } else {
                        UnifiedDataSourceConnectionState.NeedsPermission
                    }
                }
                AndroidHealthAvailability.ProviderUpdateRequired -> UnifiedDataSourceConnectionState.Error
                AndroidHealthAvailability.Unavailable -> UnifiedDataSourceConnectionState.Unavailable
            }
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            UnifiedDataSourceConnectionState.Error
        }
    }

    private var remoteUiForeground = true
    private var remoteUiWakeJob: kotlinx.coroutines.Job? = null
    private var remoteUiWakeConversation: String? = null
    private val remoteUiWakeSuppressed = mutableSetOf<String>()
    private val rejectedRemoteUiActions = mutableMapOf<String, com.nola.data.remote.api.RemoteSubmissionReceipt>()

    private fun wakeRemoteUiQueue(conversationId: String) {
        if (conversationId in remoteUiWakeSuppressed) {
            rejectedRemoteUiActions[conversationId]?.let { r -> updateConversationState(conversationId) { it.copy(rejectedQueuedUiAction = r) } }
            return
        }
        if (remoteUiWakeJob?.isActive == true && remoteUiWakeConversation == conversationId) return
        remoteUiWakeJob?.cancel(); remoteUiWakeConversation = conversationId
        remoteUiWakeJob = launchCancellable(onError = { e -> updateConversationState(conversationId) { it.copy(error = e.message) } }) {
            fun eligible() = remoteUiForeground && conversationId !in remoteUiWakeSuppressed &&
                _uiState.value.conversationId == conversationId && _uiState.value.currentModel?.source == ModelInfo.ModelSource.WebHost &&
                !_uiState.value.processingState.blocksInput && runRegistry.find(composerDrafts.ownerKey(conversationId))?.runtime?.hasOutstandingGeneration() != true
            var dispatchWitness: Pair<com.nola.data.remote.api.RemoteSubmissionIdentity, String>? = null
            while (eligible()) {
                val wakeContext = withContext(Dispatchers.IO) {
                    val intent = conversationRepo.readRemoteSubmissionIntent(conversationId)
                    val conv = conversationRepo.getConversation(conversationId)?.takeIf { it.executionBackend == "nola" } ?: return@withContext null
                    val cfg = resolveBoundHost(checkNotNull(conv.executionHostBinding))
                    val epoch = applicationRuntime.remoteUiEpoch(conversationId, cfg.expectedHostId) ?: return@withContext null
                    (intent to conv) to (cfg to epoch)
                } ?: return@launchCancellable
                val (intent, conversation) = wakeContext.first; val (configuration, epoch) = wakeContext.second
                val queue = webAgentProvider.idleUiQueueHead(conversationId, configuration, epoch)
                if (!eligible()) return@launchCancellable
                val head = queue.head ?: run { _uiState.update { it.copy(rejectedQueuedUiAction = null, cancellingQueuedUiAction = false) }; return@launchCancellable }
                val dispatch = queue.dispatch
                val witness = dispatch?.let { it.identity to it.requestDigest }
                require(dispatchWitness == null || dispatchWitness == witness) { "Queued dispatch identity changed" }
                if (witness != null) dispatchWitness = witness
                if (dispatch != null) {
                    when (dispatch.phase) {
                        RemoteSubmissionPhase.Prepared -> { delay(1000); continue }
                        RemoteSubmissionPhase.Admitted -> {
                            remoteObservationConfiguration = configuration
                            remoteObservationInitialKey = com.nola.data.remote.api.RemoteRunKey(conversationId, dispatch.identity.submissionId, dispatch.identity.assistantMessageId)
                            startRemoteConversationObservation(conversationId); return@launchCancellable
                        }
                        RemoteSubmissionPhase.Rejected, RemoteSubmissionPhase.Cancelled -> {
                            remoteUiWakeSuppressed.add(conversationId); rejectedRemoteUiActions[conversationId] = dispatch
                            if (eligible() || _uiState.value.conversationId == conversationId) _uiState.update { it.copy(rejectedQueuedUiAction = dispatch, cancellingQueuedUiAction = false) }
                            return@launchCancellable
                        }
                        else -> error("Invalid queued dispatch phase")
                    }
                }
                if (intent?.phase in setOf(RemoteSubmissionPhase.Prepared, RemoteSubmissionPhase.Bound)) return@launchCancellable
                if (!eligible() || head.kind != "user_input" || head.user_message_id != "ui:${head.command_id}:user") return@launchCancellable
                val leaseUntil = head.lease_until_ms; val now = System.currentTimeMillis()
                if (leaseUntil != null && leaseUntil > now) { delay((leaseUntil - now).coerceIn(250L, 30_000L)); continue }
                val current = conversationRepo.getConversation(conversationId) ?: return@launchCancellable
                if (!eligible() || current.configurationRevision != conversation.configurationRevision ||
                    current.executionHostBinding != conversation.executionHostBinding || resolveBoundHost(checkNotNull(current.executionHostBinding)) != configuration) return@launchCancellable
                sendMessage(requireNotNull(head.submission_text).also { require(it.isNotBlank()) }, submissionIdentity = head.command_id,
                    remoteQueuedCommandId = head.command_id, remoteQueuedConfiguration = configuration)
                return@launchCancellable
            }
        }
    }

    fun cancelRejectedQueuedUiAction() {
        val receipt = _uiState.value.rejectedQueuedUiAction ?: return
        if (_uiState.value.cancellingQueuedUiAction) return
        val conversationId = receipt.identity.conversationId
        _uiState.update { it.copy(cancellingQueuedUiAction = true) }
        launchCancellable(onError = { error ->
            updateConversationState(conversationId) { it.copy(cancellingQueuedUiAction = false, error = error.message) }
        }) {
            withContext(Dispatchers.IO) {
                val conversation = conversationRepo.getConversation(conversationId) ?: error("Conversation missing")
                val configuration = resolveBoundHost(checkNotNull(conversation.executionHostBinding))
                val epoch = checkNotNull(applicationRuntime.remoteUiEpoch(conversationId, configuration.expectedHostId))
                webAgentProvider.cancelQueuedUiInput(receipt, configuration, epoch)
            }
            com.nola.data.remote.api.clearCancelledUiQueueOwner(receipt, rejectedRemoteUiActions, remoteUiWakeSuppressed)
            if (_uiState.value.conversationId == conversationId && _uiState.value.rejectedQueuedUiAction == receipt) {
                _uiState.update { it.copy(rejectedQueuedUiAction = null, cancellingQueuedUiAction = false) }
                wakeRemoteUiQueue(conversationId)
            }
        }
    }

    private suspend fun wakeIdleQueuedUiInput(conversationId: String) {
        val state = _uiState.value
        val owner = runRegistry.find(composerDrafts.ownerKey(conversationId))
        if (state.conversationId != conversationId ||
            state.currentModel?.source == ModelInfo.ModelSource.WebHost ||
            state.processingState.blocksInput || state.permissionBlocksSubmission ||
            state.unknownEffectRecovery != null || owner?.successorCancellationRequested == true ||
            owner?.runtime?.hasOutstandingGeneration() == true) return
        val next = withContext(Dispatchers.IO) {
            if (applicationRuntime.execute(buildJsonObject {
                put("type", "active_run"); put("conversation_id", conversationId)
            }) != JsonNull) return@withContext null
            val promoted = applicationRuntime.execute(buildJsonObject {
                put("type", "promote_queued_assistant_turn")
                put("input", buildJsonObject {
                    put("conversation_id", conversationId); put("created_at_ms", System.currentTimeMillis())
                })
            })
            if (promoted != JsonNull) return@withContext promoted.jsonObject.getValue("begin").jsonObject to true
            val head = applicationRuntime.execute(buildJsonObject {
                put("type", "peek_agent_command"); put("session_id", conversationId)
            }) as? JsonObject ?: return@withContext null
            head to false
        } ?: return
        if (_uiState.value.conversationId != conversationId) return
        if (next.second) {
            require(next.first.getValue("conversation_id").jsonPrimitive.content == conversationId)
            val runId = next.first.getValue("run_id").jsonPrimitive.content
            val conversation = conversationRepo.getConversation(conversationId) ?: return
            if (_uiState.value.conversationId == conversationId) {
                resumeExistingDeviceRun(conversation, runId)
            }
            return
        }
        val head = next.first
        val commandId = head["command_id"]?.jsonPrimitive?.content ?: return
        if (head["kind"]?.jsonPrimitive?.content != "user_input" ||
            head["user_message_id"]?.jsonPrimitive?.content != "ui:$commandId:user") return
        dispatchQueuedUiInput(conversationId, commandId)
    }

    private suspend fun dispatchQueuedUiInput(conversationId: String, commandId: String) {
        val state = _uiState.value
        if (state.conversationId != conversationId || state.currentModel?.source == ModelInfo.ModelSource.WebHost ||
            state.processingState.blocksInput || state.permissionBlocksSubmission ||
            runRegistry.find(composerDrafts.ownerKey(conversationId))?.runtime?.hasOutstandingGeneration() == true) return
        var claimedOwner: String? = null
        try {
            val pending = withContext(Dispatchers.IO) {
                val active = applicationRuntime.execute(buildJsonObject {
                    put("type", "active_run"); put("conversation_id", conversationId)
                })
                if (active != JsonNull) return@withContext null
                val head = applicationRuntime.execute(buildJsonObject {
                    put("type", "peek_agent_command"); put("session_id", conversationId)
                }) as? JsonObject ?: return@withContext null
                if (head["command_id"]?.jsonPrimitive?.content != commandId) return@withContext null
                val owner = "android-ui:${UUID.randomUUID()}"
                val now = System.currentTimeMillis()
                val lease = applicationRuntime.execute(buildJsonObject {
                    put("type", "claim_next_agent_command"); put("session_id", conversationId)
                    put("lease_owner", owner); put("now_ms", now); put("lease_until_ms", now + 300_000)
                }) as? JsonObject ?: return@withContext null
                require(lease.getValue("command_id").jsonPrimitive.content == commandId &&
                    lease.getValue("session_id").jsonPrimitive.content == conversationId &&
                    lease.getValue("lease_owner").jsonPrimitive.content == owner)
                claimedOwner = owner
                val envelope = Json.parseToJsonElement(lease.getValue("payload_json").jsonPrimitive.content).jsonObject
                val submission = envelope.getValue("submission").jsonObject
                require(envelope.getValue("type").jsonPrimitive.content == "submission" &&
                    submission.getValue("type").jsonPrimitive.content == "user_input" &&
                    submission.getValue("submission_id").jsonPrimitive.content == commandId)
                val (messageId, summary) = com.nola.core.queuedUiInputPresentation(submission, conversationId, commandId)
                com.nola.core.AndroidQueuedUserAdmission(commandId, owner,
                    lease.getValue("delivery_attempt").jsonPrimitive.content.toLong(), messageId) to summary
            } ?: return
            if (_uiState.value.conversationId != conversationId) {
                releaseAgentCommandLease(conversationId, commandId, pending.first.leaseOwner)
                return
            }
            sendMessage(pending.second, submissionIdentity = commandId, queuedAdmission = pending.first)
            if (runRegistry.find(composerDrafts.ownerKey(conversationId))?.runtime?.hasOutstandingGeneration() != true) {
                releaseQueuedUiLease(conversationId, pending.first)
            }
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            claimedOwner?.let { releaseAgentCommandLease(conversationId, commandId, it, nonCancellable = true) }
            throw cancelled
        } catch (error: Exception) {
            claimedOwner?.let { releaseAgentCommandLease(conversationId, commandId, it) }
            if (_uiState.value.conversationId == conversationId) _uiState.update { it.copy(error = error.message) }
        }
    }

    private suspend fun releaseAgentCommandLease(
        conversationId: String,
        commandId: String,
        leaseOwner: String,
        nonCancellable: Boolean = false,
    ) {
        val ctx = if (nonCancellable) kotlinx.coroutines.NonCancellable + Dispatchers.IO else Dispatchers.IO
        withContext(ctx) {
            // Owner-fenced release is a no-op once BeginQueuedUserTurn consumed
            // the command. Failed preparation/cancellation leaves it recoverable.
            runCatching {
                applicationRuntime.execute(buildJsonObject {
                    put("type", "release_agent_command_lease"); put("session_id", conversationId)
                    put("command_id", commandId); put("lease_owner", leaseOwner)
                })
            }
        }
    }

    private suspend fun releaseQueuedUiLease(conversationId: String, admission: com.nola.core.AndroidQueuedUserAdmission) =
        releaseAgentCommandLease(conversationId, admission.commandId, admission.leaseOwner, nonCancellable = true)

    private val _messageEditDraft = MutableStateFlow<AndroidMessageEditDraft?>(null)
    val messageEditDraft: StateFlow<AndroidMessageEditDraft?> = _messageEditDraft.asStateFlow()

    fun beginMessageEdit(message: ConversationMessage) {
        if (_messageEditDraft.value?.busy == true || _uiState.value.processingState.blocksInput) return
        if (_uiState.value.currentModel?.source == ModelInfo.ModelSource.WebHost) return
        viewModelScope.launch {
            try {
                val source = message.conversationId
                val canonicalId = checkNotNull(message.meta?.get("nola.canonicalMessageID")) { "The original message identity is unavailable" }
                val expectedRevision = checkNotNull(message.meta?.get("nola.canonicalMessageRevision")?.toLongOrNull())
                val facts = withContext(Dispatchers.IO) {
                    val projection = applicationRuntime.loadConversationProjectionV1(source)
                    check(projection.activeRun == null && projection.taskChildOwner == null) { "Wait for the current Run to finish before editing" }
                    val original = projection.messages.single { it.messageId == canonicalId }
                    check(original.role == ConversationProjectionV1.Role.User && original.state == ConversationProjectionV1.MessageState.Completed &&
                        original.revision == expectedRevision && original.parts.size == 1)
                    val part = original.parts.single()
                    val text = when (part) {
                        is ConversationProjectionV1.Part.Text -> part.markdown.takeIf { part.isFinal }
                        is ConversationProjectionV1.Part.Historical -> part.projection.let { p ->
                            p.canonicalText?.takeIf { p.canonicalKind == "text" && p.schema == null &&
                                p.owner["conversation_id"] == JsonPrimitive(source) && p.owner["message_id"] == JsonPrimitive(canonicalId) &&
                                p.owner["part_id"] == JsonPrimitive(part.partId) && p.canonicalTextUTF8Bytes == it.toByteArray(Charsets.UTF_8).size.toLong() }
                        }
                        else -> null
                    }
                    check(text != null && text == message.text) { "The original message changed; reload it before editing" }
                    projection.revision
                }
                val remote = withContext(Dispatchers.IO) { applicationRuntime.conversationSourceOwner(source) } as? com.nola.data.local.ConversationSourceOwner.Remote
                val pending = withContext(Dispatchers.IO) { applicationRuntime.expertHostFactory.pendingEdit(source, canonicalId) }
                _messageEditDraft.value = AndroidMessageEditDraft(pending?.input ?: AndroidPrepareEditedResend(
                    UUID.randomUUID().toString(), source, canonicalId, facts, expectedRevision, message.text,
                    UUID.randomUUID().toString(), context.getString(R.string.chat_edit_resend), System.currentTimeMillis()), message.text,
                    mentions = historyMentions(message.text, message.expertMentionHistory()).map { it.copy(host = remote?.hostId, epoch = remote?.storeEpoch) },
                    outcomePending = pending != null,
                    progress = if (pending != null) context.getString(R.string.expert_host_awaiting_confirmation) else null)
            } catch (failure: Exception) {
                updateChat { it.copy(error = failure.message ?: "The original message is unavailable") }
            }
        }
    }

    fun updateMessageEditText(text: String, mentions: List<InlineExpertMention>) {
        _messageEditDraft.update { it?.takeUnless { it.busy || it.outcomePending }?.let { draft ->
            if (draft.input.editedText == text && draft.mentions == mentions) draft else draft.copy(mentions = mentions, input = draft.input.copy(editedText = text,
                operationId = UUID.randomUUID().toString(), targetConversationId = UUID.randomUUID().toString(),
                createdAtMs = System.currentTimeMillis()), error = null, progress = null) } ?: it }
    }

    fun cancelMessageEdit() {
        val draft = _messageEditDraft.value ?: return
        if (draft.busy || draft.outcomePending) return
        _messageEditDraft.value = null
        if (_uiState.value.conversationId != draft.input.sourceConversationId) loadConversation(draft.input.sourceConversationId)
    }

    fun regenerateFromUserMessage(userMessage: ConversationMessage) {
        if (_uiState.value.processingState.blocksInput) return
        val prompt = userMessage.text.trim()
        if (prompt.isEmpty()) return
        if (_uiState.value.currentModel?.source == ModelInfo.ModelSource.WebHost) {
            // A question sent from this page has no position on the computer yet, so ask
            // for it. Sending it again would leave the question and its old reply behind.
            viewModelScope.launch { truncateAndResendV2Message(userMessage, prompt) }
            return
        }
        val canonicalId = userMessage.meta?.get("nola.canonicalMessageID")
        val expectedRevision = userMessage.meta?.get("nola.canonicalMessageRevision")?.toLongOrNull()
        if (canonicalId == null || expectedRevision == null) { sendMessage(prompt, fromComposer = false); return }
        val owner = userMessage.conversationId
        launchCancellable(onError = { err ->
            if (_uiState.value.conversationId.equals(owner, ignoreCase = true)) {
                _uiState.update { it.copy(error = err.localizedMessage ?: context.getString(R.string.common_error)) }
            }
        }) {
            val raw = withContext(Dispatchers.IO) { applicationRuntime.loadConversationHeader(owner) }
                ?: throw IllegalStateException("Conversation header unavailable")
            val input = com.nola.data.local.AndroidPrepareInPlaceResend(
                UUID.randomUUID().toString(), owner, canonicalId, raw.revision, expectedRevision, prompt, System.currentTimeMillis(),
            )
            val prepared = withContext(Dispatchers.IO) { applicationRuntime.prepareInPlaceResend(input) }
            conversationLoads.invalidate()
            val priorMessages = withContext(Dispatchers.IO) { conversationRepo.getActiveMessages(owner) }
            val prefix = if (prepared.deferredRewind) priorMessages.indexOfFirst { it.id == input.messageId }.let { if (it >= 0) priorMessages.take(it) else priorMessages } else priorMessages
            if (!prepared.deferredRewind) _uiState.update { cur -> if (cur.conversationId.equals(owner, ignoreCase = true)) cur.copy(messages = prefix) else cur }
            if (_uiState.value.conversationId.equals(owner, ignoreCase = true)
                && sendMessage(prompt, submissionIdentity = prepared.runId, canonicalUserMessageId = prepared.userMessageId)
                && prepared.deferredRewind) {
                dropRetiredMessages(owner, priorMessages, prefix.size, ignoreCase = true)
            }
        }
    }

    fun submitMessageEdit() {
        val draft = _messageEditDraft.value ?: return
        if (draft.busy || draft.input.editedText.isBlank()) return
        if (mentionOnly(draft.input.editedText, draft.mentions)) { _messageEditDraft.value = draft.copy(error = context.getString(R.string.expert_mention_needs_text)); return }
        if (draft.mentions.isNotEmpty()) {
            val model = _uiState.value.currentModel
            if (model == null || model.executionCapabilitiesDeclared && !model.executionCapabilities.toolCalls) {
                _messageEditDraft.value = draft.copy(error = context.getString(R.string.expert_main_requires_tools)); return
            }
        }
        _messageEditDraft.value = draft.copy(busy = true, error = null, progress = null)
        viewModelScope.launch {
            var expertEdit = draft.outcomePending
            try {
                if (draft.outcomePending) { performExpertMessageEdit(draft); _messageEditDraft.value = null; return@launch }
                val selected = inlineSelection(draft.input.editedText, draft.mentions)
                val input = draft.input.inPlace().copy(
                    selectedExperts = selected?.get("selected_experts")?.jsonArray,
                    expertSourceEpoch = selected?.get("expected_source_store_epoch")?.jsonPrimitive?.content,
                    expertMentions = selected?.get("expert_mentions")?.jsonObject,
                )
                val existing = withContext(Dispatchers.IO) { applicationRuntime.loadRunIdentity(input.operationId) }
                if (existing != null) {
                    check(existing["conversation_id"] == JsonPrimitive(input.conversationId))
                    check(withContext(Dispatchers.IO) { applicationRuntime.loadPreparedInPlaceResend(input.operationId) }?.input == input) { "This resend intent changed" }
                    _messageEditDraft.value = null; return@launch
                }
                val prepared = withContext(Dispatchers.IO) { applicationRuntime.prepareInPlaceResend(input) }
                check(prepared.input == input && prepared.runId == input.operationId)
                val owner = input.conversationId
                conversationLoads.invalidate()
                val priorMessages = withContext(Dispatchers.IO) { conversationRepo.getActiveMessages(owner) }
                val prefix = if (prepared.deferredRewind) {
                    val boundary = priorMessages.indexOfFirst { it.id == input.messageId }
                    check(boundary >= 0) { "The original message changed; reopen it before editing" }
                    priorMessages.take(boundary)
                } else priorMessages
                if (!prepared.deferredRewind) _uiState.update { cur -> check(cur.conversationId.equals(owner, ignoreCase = true)); cur.copy(messages = prefix) }
                if (prepared.experts.isNotEmpty()) {
                    expertEdit = true
                    val manifest = withContext(Dispatchers.IO) {
                        val assoc = checkNotNull(agentRooms.forConversation(owner))
                        applicationRuntime.admitExpertMessage(AndroidAdmitExpertMessage(owner, checkNotNull(applicationRuntime.loadConversationHeader(owner)).revision,
                            assoc.room.room.id, assoc.room.revision, input.operationId, prepared.userMessageId, input.editedText, prepared.experts, input.createdAtMs))
                    }
                    dispatchExpertManifest(manifest); loadConversation(owner)
                } else {
                    if (!sendMessage(input.editedText, submissionIdentity = prepared.runId, canonicalUserMessageId = prepared.userMessageId, inlineMentions = draft.mentions)) {
                        error(_uiState.value.error ?: "Resend was not admitted")
                    }
                    kotlinx.coroutines.withTimeout(30_000) {
                        while (withContext(Dispatchers.IO) { applicationRuntime.loadRunIdentity(prepared.runId) } == null) {
                            val cur = _uiState.value
                            if (cur.processingState == ProcessingState.Error || (cur.processingState == ProcessingState.Idle && cur.error != null)) error(cur.error ?: "Resend was not admitted")
                            val committed = cur.messages.any { it.id.equals(prepared.userMessageId, ignoreCase = true) || it.meta?.get("nola.canonicalMessageID").equals(prepared.userMessageId, ignoreCase = true) }
                            if (committed && cur.processingState != ProcessingState.Idle) break
                            delay(50)
                        }
                    }
                    if (prepared.deferredRewind) dropRetiredMessages(owner, priorMessages, prefix.size)
                }
                if (prefix.none { it.role == ChatRole.user }) updateFirstMessageTitle(owner, prepared.userMessageId, input.editedText)
                _messageEditDraft.value = null
            } catch (cancel: CancellationException) {
                if (cancel is kotlinx.coroutines.TimeoutCancellationException) {
                    if (expertEdit) _messageEditDraft.update { it?.copy(busy = false, error = null, outcomePending = true, progress = context.getString(R.string.expert_host_awaiting_confirmation)) }
                    else _messageEditDraft.update { it?.copy(busy = false, error = listOfNotNull(it.progress, it.error, "Delivery has not been confirmed. Retry this same edit to inspect its durable receipt.").joinToString("\n")) }
                } else throw cancel
            } catch (pending: AndroidApplicationRuntime.ExpertHostPending) {
                _messageEditDraft.update { it?.copy(busy = false, error = null, outcomePending = true, progress = context.getString(if (pending.reopenRequired) R.string.expert_host_reopen_confirmation else R.string.expert_host_awaiting_confirmation)) }
            } catch (failure: Exception) {
                _messageEditDraft.update { cur -> cur?.let {
                    if (it.outcomePending && failure !is AndroidApplicationRuntime.ExpertHostRejected) it.copy(busy = false, error = null, progress = context.getString(R.string.expert_host_awaiting_confirmation))
                    else it.copy(busy = false, outcomePending = false, error = failure.message ?: "Edited resend was rejected")
                } }
            }
        }
    }

    private suspend fun performExpertMessageEdit(draft: AndroidMessageEditDraft) {
        val plan = withContext(Dispatchers.IO) {
            if (draft.outcomePending) applicationRuntime.prepareExpertResend(draft.input) else
            applicationRuntime.loadPreparedExpertResend(draft.input.targetConversationId)?.also {
                require(it.input == draft.input) { "This expert edit intent has already been prepared with different text" }
            } ?: applicationRuntime.prepareExpertResend(draft.input)
        }
        check(plan.input == draft.input && plan.entries.isNotEmpty())
        val manifest = withContext(Dispatchers.IO) {
            checkNotNull(applicationRuntime.expertMessageSource(plan.input.targetConversationId, plan.parentMessageId))
        }
        check(manifest.entries.size == plan.entries.size && manifest.entries.map { it.childSubmissionId }.toSet() ==
            plan.entries.map { it.prepared.runId }.toSet())
        dispatchExpertManifest(manifest)
        kotlinx.coroutines.withTimeout(30_000) {
            while (true) {
                val observed = withContext(Dispatchers.IO) { checkNotNull(applicationRuntime.loadPreparedExpertResend(plan.input.targetConversationId)) }
                check(observed.input == plan.input)
                val admitted = observed.entries.count { it.prepared.admittedRunId == it.prepared.runId }
                if (admitted == observed.entries.size) {
                    loadConversation(plan.input.targetConversationId)
                    selectedConversationAgentIds.value = plan.entries.map { it.participant.agentId }.toSet()
                    break
                }
                _messageEditDraft.update { it?.copy(progress = context.getString(R.string.chat_edit_expert_delivery_progress, admitted, observed.entries.size)) }
                delay(100)
            }
        }
    }

    fun sendMessage(
        text: String,
        messageMeta: Map<String, String>? = null,
        attachments: List<com.nola.domain.model.ModelAttachment> = emptyList(),
        submissionIdentity: String? = null,
        queuedAdmission: com.nola.core.AndroidQueuedUserAdmission? = null,
        remoteQueuedCommandId: String? = null,
        remoteQueuedConfiguration: WebAgentProvider.Config? = null,
        expertParticipantAgentIds: Set<String> = emptySet(),
        editedResend: AndroidPreparedEditedResend? = null,
        canonicalUserMessageId: String? = null,
        capturedExpertModel: com.nola.core.AndroidTurnModelSnapshot? = null,
        inlineMentions: List<InlineExpertMention> = emptyList(),
        uiAction: JsonObject? = null,
        /** False when the text did not come from the editor: whatever is being written there stays. */
        fromComposer: Boolean = submissionIdentity == null,
    ): Boolean {
        if (text.isBlank() && attachments.isEmpty()) return false
        val state = capturedExpertModel?.let { _uiState.value.copy(currentModel = it.model, currentParameters = it.parameters) } ?: _uiState.value
        if (Log.effectiveLevel() == com.nola.util.DiagnosticLevel.DEBUG) {
            val existing = runRegistry.find(composerDrafts.ownerKey(state.conversationId))
            Log.d("NolaAgentProtocol", "ui_send_received processing=${state.processingState} " +
                "preparing_picker=${preparingExpertPicker.value} permission_saving=${state.permissionSaving} permission_failed=${state.permissionSaveFailed} " +
                "child_owner=${state.taskChildOwner != null} model_present=${state.currentModel != null} " +
                "job_outstanding=${existing?.runtime?.hasOutstandingGeneration()} sealed=${existing?.hasCommittedTerminalSeal} " +
                "cancel_requested=${existing?.successorCancellationRequested}")
        }
        require(editedResend == null || (submissionIdentity == editedResend.runId &&
            state.conversationId == editedResend.input.targetConversationId && text == editedResend.input.editedText &&
            attachments.isEmpty() && messageMeta == null && queuedAdmission == null && remoteQueuedCommandId == null &&
            expertParticipantAgentIds.isEmpty()))
        if (state.taskChildOwner != null) return false
        require((remoteQueuedCommandId == null) == (remoteQueuedConfiguration == null))
        require(remoteQueuedCommandId == null || (remoteQueuedCommandId == submissionIdentity &&
            state.currentModel?.source == ModelInfo.ModelSource.WebHost && queuedAdmission == null && attachments.isEmpty()))
        if (preparingExpertPicker.value || state.processingState.blocksInput || state.permissionBlocksSubmission) return false
        val draftOwner = if (submissionIdentity == null) composerDrafts.ownerKey(state.conversationId) else null
        val pendingExpertAdmission = draftOwner?.let { pendingExpertAdmissionByDraft.find(it, state.conversationId) }
        val selectedExpertIds = if (submissionIdentity == null) pendingExpertAdmission?.selectedAgentIds ?: expertParticipantAgentIds else emptySet()
        // Only reconcile already-persisted historical expert-only intents. New inputs always enter Main.
        if (selectedExpertIds.isNotEmpty() && pendingExpertAdmission != null) {
            if (attachments.isNotEmpty() || !messageMeta.isNullOrEmpty()) {
                _uiState.update { it.copy(error = context.getString(R.string.expert_plain_text_only)) }
                return false
            }
            val owner = requireNotNull(draftOwner)
            if (!activeExpertAdmissionDrafts.add(owner)) return false
            val selectionChanged = expertParticipantAgentIds != selectedExpertIds
            selectedConversationAgentIds.value = selectedExpertIds
            _uiState.update { it.copy(processingState = ProcessingState.BuildingContext,
                error = if (selectionChanged) context.getString(R.string.expert_retrying_original_selection) else null) }
            viewModelScope.launch {
                try { admitAndFanOutExpertOnly(text, messageMeta, state, selectedExpertIds, owner) }
                catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                catch (pendingOutcome: com.nola.data.local.AndroidExpertAdmissionOutcomePending) {
                    val pending = pendingOutcome.pending
                    pendingExpertAdmissionByDraft.restore(owner, pending.input)
                    _uiState.update { current ->
                        if (current.conversationId == state.conversationId || current.conversationId == pending.input.conversationId || current.conversationId == null)
                            current.copy(conversationId = pending.input.conversationId, processingState = ProcessingState.AwaitingRecovery,
                                pendingExpertHostAdmission = pending, checkingExpertHostAdmission = false,
                                expertHostConfirmationStatus = context.getString(if (pendingOutcome.reopenRequired)
                                    R.string.expert_host_reopen_confirmation else R.string.expert_host_awaiting_confirmation), error = null)
                        else current
                    }
                }
                catch (failure: Exception) {
                    _uiState.update { current -> if (current.conversationId == state.conversationId || current.conversationId == null)
                        current.copy(processingState = ProcessingState.Error, error = if (failure is ExpertSelectionChanged)
                            context.getString(R.string.expert_profile_changed) else failure.message ?: context.getString(R.string.expert_messages_unconfirmed)) else current }
                } finally { activeExpertAdmissionDrafts.remove(owner) }
            }
            return true
        }
        // Paused goals are resumed explicitly through the inspector. A regular
        // message always enters the normal draft and admission pipeline.
        return dispatchSendMessage(
            text, messageMeta, attachments, submissionIdentity, queuedAdmission,
            remoteQueuedCommandId, remoteQueuedConfiguration, expertParticipantAgentIds,
            editedResend, canonicalUserMessageId, capturedExpertModel, inlineMentions,
            uiAction = uiAction, fromComposer = fromComposer,
        )
    }

    private data class ValidatedSendContext(
        val selectedExpertSource: ExpertPickerSource?,
        val selectedExpertContext: JsonObject?,
    )

    private fun validateSendPreconditions(
        state: ChatUiState,
        text: String,
        selectedExpertIds: Set<String>,
        inlineMentions: List<InlineExpertMention>,
    ): ValidatedSendContext? {
        if (state.permissionBlocksSubmission) return null
        val selectedExpertSource = if (inlineMentions.isEmpty()) expertPickerSource
        else inlineMentions.first().let { ref -> ref.host?.let { ExpertPickerSource(it, checkNotNull(ref.epoch)) } }
        val selectedExpertContext = runCatching {
            inlineSelection(text, inlineMentions) ?: mainExpertSelection(selectedExpertIds, selectedConversationAgentRevisions.toMap(), selectedConversationAgentParticipants.toMap())?.let { selection ->
                selectedExpertSource?.let { JsonObject(selection + ("expected_source_store_epoch" to JsonPrimitive(it.epoch))) } ?: selection
            }
        }.getOrElse { _uiState.update { it.copy(error = context.getString(R.string.expert_profile_changed)) }; return null }
        if (state.currentModel == null) {
            _uiState.update { it.copy(error = context.getString(R.string.chat_no_model_selected)) }
            return null
        }
        if (selectedExpertContext != null && state.currentModel.source != ModelInfo.ModelSource.WebHost &&
            state.currentModel.executionCapabilitiesDeclared && !state.currentModel.executionCapabilities.toolCalls) {
            _uiState.update { it.copy(error = context.getString(R.string.expert_main_requires_tools)) }
            return null
        }
        return ValidatedSendContext(selectedExpertSource, selectedExpertContext)
    }

    private fun dispatchSendMessage(
        text: String, messageMeta: Map<String, String>? = null, attachments: List<com.nola.domain.model.ModelAttachment> = emptyList(),
        submissionIdentity: String? = null, queuedAdmission: com.nola.core.AndroidQueuedUserAdmission? = null,
        remoteQueuedCommandId: String? = null, remoteQueuedConfiguration: WebAgentProvider.Config? = null,
        expertParticipantAgentIds: Set<String> = emptySet(), editedResend: AndroidPreparedEditedResend? = null,
        canonicalUserMessageId: String? = null, capturedExpertModel: com.nola.core.AndroidTurnModelSnapshot? = null,
        inlineMentions: List<InlineExpertMention> = emptyList(), expectedConversationId: String? = null, uiAction: JsonObject? = null,
        queuedMessageId: String? = null, queuedContinuation: List<String> = emptyList(),
        goalInstruction: JsonObject? = null, fromComposer: Boolean = submissionIdentity == null,
    ): Boolean {
        val state = capturedExpertModel?.let { _uiState.value.copy(currentModel = it.model, currentParameters = it.parameters) } ?: _uiState.value
        if (expectedConversationId != null && state.conversationId != expectedConversationId) return false
        val draftOwner = if (submissionIdentity == null) composerDrafts.ownerKey(state.conversationId) else null
        val selectedExpertIds = if (submissionIdentity == null) draftOwner?.let { pendingExpertAdmissionByDraft.find(it, state.conversationId) }?.selectedAgentIds ?: expertParticipantAgentIds else emptySet()
        val (selectedExpertSource, selectedExpertContext) = validateSendPreconditions(state, text, selectedExpertIds, inlineMentions) ?: return false
        val executionOwner = composerDrafts.ownerKey(state.conversationId)
        val blockedError = when {
            runRegistry.find(executionOwner)?.runtime?.hasOutstandingGeneration() == true -> R.string.chat_previous_turn_settling
            state.currentModel?.source == ModelInfo.ModelSource.Local && !runRegistry.localAvailable(executionOwner) -> R.string.chat_error_waiting_execution_resource_draft_retained
            runRegistry.find(executionOwner)?.directHistoryMissing == true && state.currentModel?.source == ModelInfo.ModelSource.WebHost -> R.string.chat_missing_host_history
            else -> null
        }
        if (blockedError != null) { _uiState.update { it.copy(error = context.getString(blockedError)) }; return false }
        val session = runRegistry.beginExecution(executionOwner, state)
        session.queuedMessageId = queuedMessageId
        var handedOver: ConversationComposerDraft? = null
        var outcomeUnknown = false
        try {
            if (state.currentModel?.source == ModelInfo.ModelSource.Local) check(runRegistry.acquireLocal(session))
            conversationLoads.invalidate()
            session.queueWindow = conversationLoads.currentGeneration()
            session.queuedHere.addAll(queuedContinuation)
            session.permission.clear(); session.trace.reset(); session.observer.reset(); session.taskObservation.reset()
            val submissionId = submissionIdentity ?: UUID.randomUUID().toString().lowercase()
            val responseId = "$submissionId:assistant"
            val responseStartedAt = System.currentTimeMillis()
            val submittedDraftOwner = composerDrafts.ownerKey(state.conversationId)
            val submittedDraftCapture = if (fromComposer) composerDrafts.captureSubmission(submittedDraftOwner) else null
            // The question stands above its reply from the first frame and leaves the editor in the same one.
            val asked = if (submissionIdentity != null) null else ConversationMessage(
                id = submissionId, conversationId = state.conversationId ?: draftConversationId(submittedDraftOwner),
                role = ChatRole.user, text = text, meta = messageMeta,
            )
            handedOver = submittedDraftCapture?.draft?.also { it.handOver() }
            _uiState.update { it.beginAssistantTurn(responseId, responseStartedAt).run { if (asked == null) this else copy(messages = messages + asked) } }
            session.state.value = _uiState.value
            runRegistry.start(session) {
                try {
                    if (submittedDraftCapture != null) { session.submittedDraft = composerDrafts.prepareSubmission(submittedDraftCapture); session.submittedDraftRunId = submissionId }
                    val convId = ensureConversation(state, submittedDraftOwner)
                    val conv = conversationRepo.getConversation(convId) ?: error(context.getString(R.string.chat_conversation_unavailable))
                    check(state.conversationId == null || state.configurationRevision == conv.configurationRevision) { context.getString(R.string.chat_error_config_changed) }
                    val model = capturedExpertModel?.model ?: checkNotNull(conv.selectedModelInfo) { context.getString(R.string.chat_error_select_model_before_starting) }
                    check(model.source != ModelInfo.ModelSource.Local || runRegistry.acquireLocal(session)) { context.getString(R.string.chat_error_waiting_execution_resource_draft_retained) }
                    val baseParameters = capturedExpertModel?.parameters ?: conversationRepo.modelParameters(convId, model, modelSettings(model))
                    val liveBotEffort = if (conv.botId != null && baseParameters.reasoningPreference.isNullOrBlank()) {
                        withContext(Dispatchers.IO) {
                            runCatching { applicationRuntime.conversationRuntimeSnapshot(convId).control.reasoningEffort }.getOrNull()
                        }
                    } else null
                    val savedParameters = if (!liveBotEffort.isNullOrBlank()) {
                        applyRuntimeReasoningEffort(baseParameters, liveBotEffort, reasoningEfforts(model))
                    } else baseParameters
                    val frozenHost = if (model.source == ModelInfo.ModelSource.WebHost) resolveBoundHost(checkNotNull(conv.executionHostBinding)) else null
                    if (selectedExpertContext != null) {
                        require(if (frozenHost == null) selectedExpertSource == null else selectedExpertSource?.host == frozenHost.expectedHostId) { context.getString(R.string.expert_profile_changed) }
                        if (frozenHost != null) withContext(Dispatchers.IO) { mainExpertDirectory(expertRoomRepository(convId, selectedExpertSource?.epoch), inline = inlineMentions.isNotEmpty()) }
                    }
                    check(remoteQueuedConfiguration == null || frozenHost == remoteQueuedConfiguration) { "The queued UI command's Host connection changed; reload the original conversation" }
                    val publishConversation = composerDrafts.ownerKey(displayedState.value.conversationId) == submittedDraftOwner
                    runRegistry.bind(session, convId)
                    // Together: an identity without its revision reads as a chat that is still opening, and the page would be replaced.
                    if (publishConversation) displayedState.update { it.copy(conversationId = convId, configurationRevision = conv.configurationRevision) }
                    _uiState.update { it.copy(conversationId = convId, configurationRevision = conv.configurationRevision) }
                    val usesCanonicalDeviceCore = model.source != ModelInfo.ModelSource.WebHost
                    val requestedPermission = conv.permissionMode?.takeIf { state.conversationId == null || !usesCanonicalDeviceCore }
                        ?.let { AndroidAgentPermissionMode.fromWireValue(it) }
                    val confirmedPermission = if (usesCanonicalDeviceCore) {
                        val effective = withContext(Dispatchers.IO) { applicationRuntime.conversationPermissionMode(convId) }
                        if (requestedPermission != null && requestedPermission != effective) {
                            throw UnconfirmedPermission(requestedPermission, context.getString(R.string.chat_permission_state_failed))
                        }
                        effective
                    } else state.permissionMode
                    _uiState.update { it.copy(permissionMode = confirmedPermission) }
                    val turnState = state.copy(currentModel = model, currentParameters = savedParameters,
                        permissionMode = confirmedPermission, generationOverride = com.nola.domain.model.ConversationGenerationOverride())
                    check(goalInstruction == null || (usesCanonicalDeviceCore && conv.executionHostBinding == null)) {
                        context.getString(R.string.goal_operation_failed)
                    }
                    val turnModel = if (usesCanonicalDeviceCore) {
                        if (editedResend != null) agentTurnService.captureEditedResendModel(editedResend.source.model)
                        else capturedExpertModel ?: agentTurnService.captureModel(model, savedParameters)
                    } else null
                    ensureTraceSession(convId)
                    val activeMessages = conversationRepo.getActiveMessages(convId)
                    val userMsg = ConversationMessage(
                        id = editedResend?.userMessageId ?: canonicalUserMessageId ?: queuedAdmission?.userMessageId ?: remoteQueuedCommandId?.let { "ui:$it:user" } ?: submissionId,
                        conversationId = convId, role = ChatRole.user, text = text, meta = messageMeta,
                    )
                    if (usesCanonicalDeviceCore) {
                        check(com.nola.data.local.AndroidApplicationRuntime.isAvailable) { "A compatible Nola Application runtime is required for local and API model execution" }
                    } else {
                        remoteConversationObserver.reset(); remoteSubmissionIntent = null; remoteAdmissionReceipt = null
                        executionSession.directPrepared = null; remoteObservationInitialKey = null; remoteJournalTurn = null
                        remoteObservationConfiguration = checkNotNull(frozenHost); remoteSubmissionAdmitted = false; executionSession.v2TurnCompleted = false
                    }
                    // A different client may have already consumed this queue head.
                    // Publish queued user text only after the matching admission receipt.
                    _uiState.update {
                        it.copy(messages = when {
                                queuedMessageId != null -> it.messages
                                asked != null && it.messages.any { shown -> shown.id == asked.id } ->
                                    it.messages.map { shown -> if (shown.id == asked.id) userMsg else shown }
                                else -> it.messages + userMsg
                            },
                            processingState = ProcessingState.Streaming, conversationId = convId)
                    }
                    if (usesCanonicalDeviceCore) {
                        val toolPlan = localToolPlan(convId, turnState)
                        val modelTools = turnModel?.modelFacingTools(toolPlan.tools) ?: toolPlan.tools
                        val contextRoute = if (model.source == ModelInfo.ModelSource.Local) AndroidContextRoute.Local else AndroidContextRoute.Cloud
                        check(editedResend == null || activeMessages.isEmpty()) { "Edited resend cannot inherit history" }
                        val prepared = if (editedResend != null) null else prepareFinalContext(conv, activeMessages + userMsg, text, contextRoute, modelTools, turnState = turnState)
                        prepared?.let { recordPreparedDataSourceUsage(it, convId, contextRoute) }
                        runDeviceAgentResponse(
                            input = text, convId = convId, prepared = prepared, state = turnState, toolPlan = toolPlan, attachments = attachments,
                            canonicalTurn = AndroidCanonicalTurnDescriptor(
                                conversationId = convId, conversationTitle = conv.title.orEmpty(), submissionId = submissionId,
                                userMessageId = queuedAdmission?.userMessageId ?: userMsg.id, queuedUserAdmission = queuedAdmission,
                                queuedMessageId = queuedMessageId,
                                editedResendOperationId = editedResend?.input?.operationId, userText = text,
                                userContentJson = messageMeta?.let { vals -> JsonObject(vals.mapValues { JsonPrimitive(it.value) }).toString() },
                                createdAtMs = responseStartedAt, mainExpertSelection = selectedExpertContext,
                                expectedConfigurationRevision = conv.configurationRevision,
                                expectedParentMessageId = activeMessages.lastOrNull()?.let { it.meta?.get("nola.canonicalMessageID") ?: it.id },
                            ),
                            modelSnapshot = turnModel,
                            goalInstruction = goalInstruction,
                        )
                    } else {
                        streamAgentResponse(
                            ModelInput(messages = listOf(mapOf("role" to "user", "content" to text)), attachments = attachments),
                            convId, submissionId, userMsg, conv.configurationRevision, activeMessages.lastOrNull()?.id, remoteQueuedCommandId,
                            selectedExpertContext?.get("selected_experts")?.jsonArray, selectedExpertContext?.get("expected_source_store_epoch")?.jsonPrimitive?.content,
                            selectedExpertContext?.get("expert_mentions")?.jsonObject, uiAction,
                            initialPermission = requestedPermission, queuedMessageId = queuedMessageId,
                            conversationTitle = conv.title.orEmpty(),
                        )
                    }
                } catch (e: Exception) {
                    if (e is CancellationException) {
                        if (!session.retired && session.successorCancellationRequested && session.state.value.activeResponseId == responseId &&
                            !session.hasCommittedTerminalSeal && session.state.value.executionHostBinding == null &&
                            session.state.value.currentModel?.source != ModelInfo.ModelSource.WebHost) {
                            // Cancellation before admission has no terminal message to render.
                            session.state.update { it.withClearedInteractiveQueues(ProcessingState.Idle, thinkingFinished = true,
                                terminalToolStatus = "cancelled") }
                        }
                        throw e
                    }
                    if (session.retired) return@start
                    if (queuedMessageId != null && e.isStaleQueueItem() && !session.draftRetired) {
                        state.conversationId?.let { restoreRejectedQueue(session, it) }
                        return@start
                    }
                    Log.e("ChatViewModel", "Chat turn failed", e)
                    val failureMessage = if (e is com.nola.data.local.AndroidApplicationRuntime.RejectedMutation && (mainExpertRequiresTools(e.code) || mainExpertRequiresTools(e.message)))
                        context.getString(R.string.expert_main_requires_tools) else hostFailureText(e)
                    if (!session.dispatchStarted && remoteSubmissionIntent == null) {
                        val visible = displayedState.value.activeResponseId == responseId
                        // A prepared draft may already have acquired a real conversation owner.
                        // Retain that binding for retry instead of allocating a second executor.
                        val bound = session.state.value
                        val base = session.preparationBase.copy(
                            conversationId = bound.conversationId,
                            configurationRevision = bound.configurationRevision,
                            v2SessionId = bound.v2SessionId,
                            permissionMode = bound.permissionMode,
                        )
                        val restored = if (e is UnconfirmedPermission) base.copy(
                            permissionSaving = false, permissionSaveFailed = true, failedPermissionMode = e.requested,
                        ) else base.copy(error = failureMessage)
                        session.state.value = restored; if (visible) displayedState.value = restored
                        return@start
                    }
                    val observeHost = state.currentModel?.source == ModelInfo.ModelSource.WebHost && remoteSubmissionIntent != null
                    val pending = e as? com.nola.data.local.AndroidApplicationRuntime.PendingMutation
                    _uiState.update { cur ->
                        val hasPartialProgress = cur.journalResponse != null ||
                            cur.currentResponse.isNotBlank() || cur.thinking.isNotBlank() || cur.toolEvents.isNotEmpty()
                        val erroredBase = cur.withClearedInteractiveQueues(
                            processingState = if (observeHost || pending != null) ProcessingState.AwaitingRecovery else ProcessingState.Error,
                            thinkingFinished = true,
                            terminalToolStatus = "error",
                        ).copy(
                            error = if (observeHost) failureMessage else failureMessage ?: context.getString(R.string.common_unknown_error),
                            pendingCommandId = if (observeHost) cur.pendingCommandId else pending?.requestId,
                            replyProgress = null,
                        )
                        val convIdForPartial = cur.conversationId
                        val respIdForPartial = cur.activeResponseId
                        val finalized = when {
                            !hasPartialProgress || convIdForPartial == null || respIdForPartial == null -> erroredBase.copy(
                                activeResponseId = null, activeResponseStartedAt = null,
                                journalResponse = null, currentResponse = "", thinking = "", thinkingFinished = true,
                                toolEvents = emptyList(),
                            )
                            cur.journalResponse != null -> erroredBase.completeAssistantTurn(cur.journalResponse).copy(
                                processingState = erroredBase.processingState,
                                error = erroredBase.error,
                                pendingCommandId = erroredBase.pendingCommandId,
                            )
                            else -> completeV2TurnState(
                                erroredBase, convIdForPartial, cur.v2SessionId, "", respIdForPartial,
                                cur.activeResponseStartedAt ?: System.currentTimeMillis(),
                            ).copy(
                                processingState = erroredBase.processingState,
                                error = erroredBase.error,
                                pendingCommandId = erroredBase.pendingCommandId,
                            )
                        }
                        finalized
                    }
                    outcomeUnknown = observeHost
                    if (observeHost) _uiState.value.conversationId?.let(::startRemoteConversationObservation)
                } finally {
                    if (!session.draftRetired) submittedDraftCapture?.draft?.takeBack(outcomeUnknown)
                    if (queuedAdmission != null && state.conversationId != null) releaseQueuedUiLease(state.conversationId, queuedAdmission)
                    clearGenerationJobIfCurrent(coroutineContext[Job])
                }
            }
        } catch (error: Throwable) {
            handedOver?.takeBack(); runRegistry.releaseLocal(session); runRegistry.remove(executionOwner); throw error
        }
        return true
    }

    private suspend fun runDeviceAgentResponse(
        input: String,
        convId: String,
        prepared: AndroidPreparedContext?,
        state: ChatUiState,
        toolPlan: AgentCoreAndroidToolPlan,
        attachments: List<com.nola.domain.model.ModelAttachment>,
        canonicalTurn: AndroidCanonicalTurnDescriptor,
        recoverExistingRun: Boolean = false,
        modelSnapshot: com.nola.core.AndroidTurnModelSnapshot? = null,
        goalInstruction: JsonObject? = null,
    ) {
        var mayContinue = runSingleDeviceAgentResponse(input, convId, prepared, state, toolPlan,
            attachments, canonicalTurn, recoverExistingRun, modelSnapshot, goalInstruction)
        while (mayContinue && !executionSession.retired && !executionSession.successorCancellationRequested) {
            kotlinx.coroutines.currentCoroutineContext().let { context ->
                if (context[Job]?.isActive == false) throw kotlinx.coroutines.CancellationException()
            }
            val accepted = withContext(Dispatchers.IO) {
                applicationRuntime.execute(buildJsonObject {
                    put("type", "promote_queued_assistant_turn")
                    put("input", buildJsonObject {
                        put("conversation_id", convId); put("created_at_ms", System.currentTimeMillis())
                    })
                })
            }
            if (accepted == JsonNull) return
            val begin = accepted.jsonObject.getValue("begin").jsonObject
            require(begin.getValue("conversation_id").jsonPrimitive.content == convId)
            val runId = begin.getValue("run_id").jsonPrimitive.content
            val next = withContext(Dispatchers.IO) {
                agentTurnService.recoveryDescriptor(convId, canonicalTurn.conversationTitle, runId)
            }
            // Exact recovery deliberately has no new user-message input.
            require(next.assistantMessageId == begin.getValue("assistant_message_id").jsonPrimitive.content)
            // Cancellation after admission preserves the independent Run for
            // exact recovery; never dispatch it with the predecessor's stop.
            if (executionSession.successorCancellationRequested || executionSession.retired) return
            _uiState.update { it.bindRecoveredAssistant(next).copy(agentPermissionRequest = null, agentPermissionAction = null) }
            mayContinue = runSingleDeviceAgentResponse("", convId, null, _uiState.value,
                localToolPlan(convId, _uiState.value), emptyList(), next, true, null)
        }
    }

    private suspend fun runSingleDeviceAgentResponse(
        input: String, convId: String, prepared: AndroidPreparedContext?, state: ChatUiState, toolPlan: AgentCoreAndroidToolPlan,
        attachments: List<com.nola.domain.model.ModelAttachment>, canonicalTurn: AndroidCanonicalTurnDescriptor,
        recoverExistingRun: Boolean = false, modelSnapshot: com.nola.core.AndroidTurnModelSnapshot? = null,
        goalInstruction: JsonObject? = null,
    ): Boolean {
        executionSession.hasCommittedTerminalSeal = false
        val turn = agentTurnService.start(AndroidAgentTurnRequest(
            model = if (recoverExistingRun) null else modelSnapshot ?: agentTurnService.captureModel(
                checkNotNull(state.currentModel) { context.getString(R.string.chat_error_select_model_before_starting) }, state.effectiveGenerationParameters),
            sessionId = convId, input = input,
            history = prepared?.modelInput?.canonicalMessages?.dropLastUserMessage()?.mapNotNull(::agentCoreMessage).orEmpty(),
            tools = modelSnapshot?.modelFacingTools(prepared?.modelInput?.tools ?: toolPlan.tools) ?: prepared?.modelInput?.tools ?: toolPlan.tools,
            toolPlan = toolPlan,
            config = AgentCoreRuntimeConfig(
                executionMode = AndroidAgentExecutionMode.DeviceLocal.wireValue, maxIterations = 0,
                contextWindowTokens = state.effectiveGenerationParameters.maxContextTokens,
                compactThresholdTokens = state.effectiveGenerationParameters.compactThresholdTokens,
                grantedCapabilities = toolPlan.grantedCapabilities,
            ),
            preparedReferences = prepared?.modelReferences().orEmpty().filterNot { it.contextKind == "attachment" },
            responseStyle = state.responseStyle, customSystemPrompt = state.currentParameters.customSystemPrompt,
            enableThinking = state.currentParameters.enableThinking, attachments = attachments,
            canonicalTurn = canonicalTurn, recoverExistingRun = recoverExistingRun, goalInstruction = goalInstruction,
            resultEgressAuthorized = state.agentMode, delegationEnabled = state.agentMode, planMode = state.planMode,
        ))
        turnRuntime.bindAgentTurnHandle(turn)
        var localJournalProjection: ConversationProjectionV1? = null
        var localJournalAdmissions: List<ConversationMessage> = emptyList()
        var responseFinalized = false; var mayContinue = false
        try {
            executionSession.dispatchStarted = true
            turn.events.collect { event ->
                if (executionSession.retired || _uiState.value.conversationId != convId || turnRuntime.agentTurnHandle() !== turn) return@collect
                when (event) {
                    is DeviceAgentCoordinatorEvent.Admitted -> {
                        require(event.conversationId == convId && event.submissionId == canonicalTurn.submissionId)
                        retireSubmittedDraft(canonicalTurn.queuedMessageId?.let {
                            ConversationMessage(id = canonicalTurn.userMessageId, conversationId = convId,
                                role = ChatRole.user, text = canonicalTurn.userText, createdAt = canonicalTurn.createdAtMs)
                        })
                    }
                    is DeviceAgentCoordinatorEvent.ModelRetry -> _uiState.update { it.copy(modelRetry = event.message) }
                    is DeviceAgentCoordinatorEvent.JournalPublications -> for (cursor in event.cursors) {
                        val identity = cursor.getValue("identity").jsonObject
                        require(identity.getValue("conversation_id").jsonPrimitive.content == convId && identity.getValue("run_id").jsonPrimitive.content == canonicalTurn.submissionId) { "Local journal belongs to another conversation or Run" }
                        val messageId = identity.getValue("assistant_message_id").jsonPrimitive.content
                        val (updated, decodedThinking, decodedTools) = withContext(Dispatchers.IO) {
                            if (localJournalProjection?.messages?.none { it.messageId == messageId } != false) {
                                localJournalProjection = conversationRepo.getProjectionWindow(convId, null).projection
                                localJournalAdmissions = CanonicalConversationProjector.project(checkNotNull(localJournalProjection))
                            }
                            val projection = checkNotNull(localJournalProjection)
                            val source = checkNotNull(projection.messages.find { it.messageId == messageId }) { "Local journal message has no visible canonical admission" }
                            val projected = CanonicalConversationProjector.project(projection.copy(messages = listOf(source.copy(parts = assistantJournal.displayParts(cursor, source.revision))))).single()
                            Triple(projected, if (messageId == canonicalTurn.assistantMessageId) decodeAgentThinkingFromMeta(projected.meta) else "",
                                if (messageId == canonicalTurn.assistantMessageId) decodeHostToolEventsFromMeta(projected.meta) else emptyList())
                        }
                        _uiState.update { s ->
                            if (s.conversationId != convId || turnRuntime.agentTurnHandle() !== turn) s else {
                                val messages = CanonicalConversationProjector.mergeJournalMessage(s.messages, localJournalAdmissions, updated)
                                if (messageId != canonicalTurn.assistantMessageId) s.copy(messages = messages)
                                else s.copy(messages = messages, modelRetry = null, journalResponse = updated, currentResponse = updated.text, thinking = decodedThinking, toolEvents = decodedTools)
                            }
                        }
                    }
                    is DeviceAgentCoordinatorEvent.PermissionRequested -> if (!executionSession.successorCancellationRequested) {
                        _uiState.update { it.copy(agentPermissionRequest = event.request, agentPermissionAction = null) }
                    }
                    is DeviceAgentCoordinatorEvent.Completed -> {
                        val terminalKind = (event.seal.result["value"] as? JsonObject)?.get("kind")?.jsonPrimitive?.contentOrNull ?: event.seal.result["kind"]?.jsonPrimitive?.contentOrNull
                        // The display fallback from turn_completed has no committed seal.
                        // Only a successful Core receipt can authorize sending the next item.
                        mayContinue = canonicalTurn.automationLease == null && canonicalTurn.automationSpec == null &&
                            (event.status == null || event.status == "completed") &&
                            event.seal.sealDigest.isNotBlank() && terminalKind in setOf("answered", "action_completed")
                        require(event.seal.conversationId == convId && event.seal.runId == canonicalTurn.submissionId &&
                            event.seal.assistantMessageId == canonicalTurn.assistantMessageId && event.seal.coreSessionId == turn.coreSessionId) { "Local completion seal belongs to another execution owner" }
                        executionSession.completedForQueue = mayContinue
                        executionSession.markTerminalCommitted(); refreshPermissionOwnerProjection(executionSession)
                        _uiState.update { it.copy(agentPermissionRequest = null, agentPermissionAction = null) }
                        if (!responseFinalized) {
                            finalizeResponse(convId) { _uiState.value.conversationId == convId && _uiState.value.activeResponseId == canonicalTurn.assistantMessageId && turnRuntime.agentTurnHandle() === turn }
                            presentSealedRunResult(convId, event.seal.result); responseFinalized = true
                        }
                    }
                }
            }
            if (!responseFinalized && _uiState.value.conversationId == convId && turnRuntime.agentTurnHandle() === turn) error("Local Agent stream ended without an exact committed terminal seal")
        } finally { turnRuntime.clearAgentTurnHandle(turn) }
        return mayContinue && responseFinalized
    }

    private suspend fun streamAgentResponse(
        input: ModelInput, convId: String, submissionId: String, userMessage: ConversationMessage,
        expectedConfigurationRevision: Long?, expectedParentMessageId: String?, queuedUserCommandId: String? = null,
        selectedExperts: JsonArray? = null, expertSourceEpoch: String? = null, expertMentions: JsonObject? = null, uiAction: JsonObject? = null,
        initialPermission: AndroidAgentPermissionMode?, conversationTitle: String, queuedMessageId: String?,
    ) {
        remoteConversationObserver.reset()
        val configuration = checkNotNull(remoteObservationConfiguration)
        val hostId = configuration.expectedHostId.also { require(it.isNotBlank()) }
        val owner = com.nola.data.local.AndroidJournalTurn(hostId, convId, submissionId, "$submissionId:assistant")
        remoteJournalTurn = owner; executionSession.v2TurnCompleted = false
        check(!executionSession.directHistoryMissing) { context.getString(R.string.chat_missing_host_history) }
        executionSession.directHistoryJob?.cancel()
        val linkedId = _uiState.value.v2SessionId ?: readHostSession(hostId, convId)
        val borrowed = hostSessionReference(convId)?.get("handoff") == JsonPrimitive(true)
        if (borrowed) check(linkedId != null && continuity.owns(convId)) { context.getString(R.string.handoff_lost) }
        val isFreshRemote = linkedId == null
        val remoteConvId = linkedId ?: webAgentProvider.v2CreateConversation(conversationTitle, configuration, initialPermission)
            .also { rememberHostSession(hostId, convId, it) }
        val preselectedOverride = _uiState.value.activeHostModelOverride?.trim()?.takeIf { it.isNotEmpty() && it != "web-host" }
        if (isFreshRemote && preselectedOverride != null) {
            runCatching {
                withContext(Dispatchers.IO) { webAgentProvider.updateConversationModelOverride(remoteConvId, preselectedOverride, configuration) }
            }
        }
        executionSession.directHostHistory = true; _uiState.update { it.copy(v2SessionId = remoteConvId) }
        // Only a confirmed first-message choice may initialize the Host policy. Existing
        // conversations use their Host's control state, including changes from another device.
        val permission = webAgentProvider.conversationPermissionMode(remoteConvId, configuration)
        if (isFreshRemote && initialPermission != null && permission != initialPermission) {
            throw UnconfirmedPermission(initialPermission, context.getString(R.string.chat_permission_state_failed))
        }
        _uiState.update { it.copy(permissionMode = permission) }
        val state = _uiState.value
        val grants = prefs.hostDeviceGrants.first().takeIf { it.enabled && it.identity.isNotBlank() && it.identity == hostId }
        val capabilities = grants?.capabilities.orEmpty()
        val tools = webAgentProvider.contextToolSchemas(remoteConvId, grants != null, capabilities, permission, configuration)
        val request = webAgentProvider.prepareAgentRequest(
            input = input.copy(tools = tools), conversationId = remoteConvId, agentMode = state.agentMode,
            responseStyle = state.responseStyle, customSystemPrompt = state.currentParameters.customSystemPrompt,
            hybridDeviceToolsEnabled = grants != null, hybridDeviceCapabilities = capabilities,
            executionBackend = state.currentExecutionBackend, submissionId = submissionId, currentUserDisplayText = userMessage.text,
            configuration = configuration, queuedUserCommandId = queuedUserCommandId, queuedMessageId = queuedMessageId,
            expectedConfigurationRevision = expectedConfigurationRevision.takeIf { convId == remoteConvId },
            expectedParentMessageId = expectedParentMessageId.takeIf { convId == remoteConvId },
            selectedExperts = selectedExperts, expertSourceEpoch = expertSourceEpoch, expertMentions = expertMentions,
            mainAgentDispatch = state.expertContextOwner == null, uiAction = uiAction,
        )
        if (borrowed) check(continuity.owns(convId)) { context.getString(R.string.handoff_lost) }
        val frozen = preparePairedSubmission(request, handoff = borrowed, transport = webAgentProvider.submissionTransport(configuration))
        if (!currentRemoteJournal(owner)) return
        val bound = RemoteSubmissionIntent(frozen.identity, frozen.requestDigest, RemoteSubmissionPhase.Bound)
        rememberHostSession(hostId, convId, remoteConvId, bound = bound)
        if (borrowed) check(continuity.owns(convId)) { context.getString(R.string.handoff_lost) }
        executionSession.directPrepared = bound; executionSession.dispatchStarted = true
        var streamPermitsAdvance = true
        try {
            webAgentProvider.streamFrozenSubmission(frozen, configuration).collect { event ->
                if (!currentRemoteJournal(owner)) return@collect
                if (event is SseEvent.SubmissionReceipt) {
                    val receipt = decodeRemoteSubmissionReceipt(event.receipt, frozen.identity, frozen.requestDigest)
                    require(receipt.phase == RemoteSubmissionPhase.Admitted)
                    remoteAdmissionReceipt = receipt; remoteSubmissionAdmitted = true
                    retireSubmittedDraft(userMessage)
                    // The list names the chat while its first reply is still being written.
                    if (isFreshRemote) updateFirstMessageTitle(convId, userMessage.id, userMessage.text, admittedByHost = true)
                } else {
                    if (event is SseEvent.Error) {
                        if (event.code == "queued_message_stale") throw AndroidApplicationRuntime.RejectedMutation(event.message, event.code)
                        error(event.message)
                    }
                    require(remoteSubmissionAdmitted) { "Host response preceded submission admission" }
                    when (event) {
                        is SseEvent.AssistantJournal -> {
                            require(event.envelope["source_host_id"] == JsonPrimitive(hostId) && event.envelope["session_id"] == JsonPrimitive(remoteConvId))
                            require(event.envelope.getValue("through").jsonObject.getValue("identity") == checkNotNull(remoteAdmissionReceipt?.admission).getValue("identity"))
                        }
                        is SseEvent.AssistantTerminal -> require(event.envelope["source_host_id"] == JsonPrimitive(hostId) &&
                            event.envelope["session_id"] == JsonPrimitive(remoteConvId) && event.envelope["run_id"] == JsonPrimitive(frozen.identity.submissionId))
                        is SseEvent.CoreProjectionHint -> require(event.conversationId == remoteConvId)
                        is SseEvent.ContextUsageChanged -> {
                            require(event.envelope["session_id"] == JsonPrimitive(remoteConvId))
                            handleAgentEvent(SseEvent.ContextUsageChanged(JsonObject(event.envelope + ("session_id" to JsonPrimitive(convId)))), convId)
                        }
                        is SseEvent.TurnLifecycle -> {
                            require(event.envelope["session_id"] == JsonPrimitive(remoteConvId))
                            if (event.envelope["type"]?.jsonPrimitive?.content in setOf("turn_failed", "turn_cancelled")) {
                                streamPermitsAdvance = false
                            }
                        }
                        is SseEvent.V2TurnCompleted -> {
                            require(event.sessionId == remoteConvId)
                            if (event.cancelled || (event.status != null && event.status != "completed")) streamPermitsAdvance = false
                            handleAgentEvent(event, convId)
                        }
                        else -> handleAgentEvent(event, convId)
                    }
                }
            }
        } catch (failure: Exception) {
            if (failure is CancellationException) throw failure
            streamPermitsAdvance = false
            val queueConflict = queuedMessageId != null && !remoteSubmissionAdmitted && (
                failure is com.nola.data.remote.sse.SseStatusException && failure.statusCode == 409 ||
                    failure.isStaleQueueItem()
            )
            if (queueConflict && currentRemoteJournal(owner)) {
                // The SSE transport can report only the HTTP status. Reconcile the
                // exact prepared request before treating a 409 as not admitted.
                val phase = runCancellable {
                    val transport = webAgentProvider.submissionTransport(configuration)
                    suspend fun reconcile(cancel: Boolean): RemoteSubmissionPhase {
                        val receipt = transport(frozen.reconciliationRequest(cancel)).getValue("result").jsonObject
                        return decodeRemoteSubmissionReceipt(receipt, frozen.identity, frozen.requestDigest).phase
                    }
                    val observed = reconcile(false)
                    if (observed == RemoteSubmissionPhase.Prepared) reconcile(true) else observed
                }.getOrNull()
                if (phase == RemoteSubmissionPhase.Cancelled || phase == RemoteSubmissionPhase.Rejected) {
                    if (currentRemoteJournal(owner)) restoreRejectedQueue(executionSession, convId)
                    return
                }
            }
            if (currentRemoteJournal(owner)) {
                // Drain once before entering recovery. A late paced flush would
                // otherwise change AwaitingRecovery back to Streaming.
                executionSession.v2DeltaCoalescer.flush(_uiState)
                permissionSession.clear()
                val message = if (queueConflict) context.getString(R.string.chat_queue_error) else failure.message
                _uiState.update { it.withClearedInteractiveQueues(ProcessingState.AwaitingRecovery, message, terminalToolStatus = "unknown") }
            }
        }
        val session = executionSession
        val awaitingTerminal = currentRemoteJournal(owner)
        // A normal turn_completed has already replaced the live bubble and
        // cleared activeResponseId. Do not fetch and replace that history again.
        // Only a locally queued continuation needs the exact Host seal.
        val queued = session.queuedHere.firstOrNull()
        val sendsNext = session.v2TurnCompleted && streamPermitsAdvance && queued != null
        if (awaitingTerminal || sendsNext || session.directHostHistory) {
            if (awaitingTerminal) session.v2DeltaCoalescer.flush(session.state)
            val scope = executionScope
            kotlin.coroutines.coroutineContext[Job]?.invokeOnCompletion { failure ->
                scope.launch {
                    fun sameOwner() = !session.retired && session.journalTurn === owner &&
                        session.directPrepared === bound && session.configuration === configuration
                    if (!sameOwner()) return@launch
                    if (awaitingTerminal) {
                        if (currentRemoteJournal(owner)) observeDirectHostHistory(convId, configuration,
                            afterSend = failure == null && streamPermitsAdvance)
                        return@launch
                    }
                    if (session.state.value.queuedMessages.firstOrNull()?.hostSend == true) {
                        observeDirectHostHistory(convId, configuration, afterReply = true)
                        return@launch
                    }
                    if (!sendsNext) return@launch
                    if (failure != null || session.successorCancellationRequested || session.queuedHere.firstOrNull() != queued ||
                        session.queueWindow != conversationLoads.currentGeneration()) return@launch
                    val observation = runCancellable { observePairedRun(configuration, frozen.identity) }.getOrElse {
                        if (sameOwner()) session.state.update { state -> state.copy(queueErrorRes = R.string.chat_queue_error) }
                        return@launch
                    }
                    if (sameOwner() && observation.canSubmit && observation.admission == session.receipt?.admission &&
                        observation.sealKind in setOf("answered", "action_completed")) advanceQueuedAfterSuccess(session)
                }
            }
        }
    }

    private fun currentRemoteJournal(owner: com.nola.data.local.AndroidJournalTurn): Boolean =
        !executionSession.retired && remoteJournalTurn === owner && _uiState.value.conversationId == owner.conversationId && _uiState.value.activeResponseId == owner.assistantMessageId

    private fun presentSealedRunResult(conversationId:String,result:JsonObject?) {
        val value=result?.get("value") as? JsonObject ?:return
        if(value["kind"]!=JsonPrimitive("blocked"))return
        val overBudget=(value["reason"] as? JsonObject)?.get("code")==JsonPrimitive("context.input_budget_exceeded")
        if(overBudget&&result["run_id"]==executionSession.submittedDraftRunId?.let(::JsonPrimitive))executionSession.submittedDraft?.let { composerDrafts.restoreBlockedSubmission(it,conversationId) }
        _uiState.update { it.copy(error=context.getString(if(overBudget)R.string.chat_context_budget_exceeded else R.string.chat_run_blocked)) }
    }

    private suspend fun verifyRemoteTerminal(owner: com.nola.data.local.AndroidJournalTurn, digest: String? = null, candidateRunId: String? = null): Boolean {
        if (!remoteSubmissionAdmitted) return false
        if (!currentRemoteJournal(owner)) return false
        val transport = checkNotNull(remoteJournalTransport)
        val heads = withContext(Dispatchers.IO) {
            assistantJournal.receiveTerminal(owner, transport, { currentRemoteJournal(owner) }, digest, candidateRunId)
        } ?: return false
        if (!currentRemoteJournal(owner)) return false
        require(heads.any { it.getValue("identity").jsonObject["assistant_message_id"]?.jsonPrimitive?.content == owner.assistantMessageId })
        executionSession.permissionSourceUnconfirmed = false
        val usage = conversationRepo.getContextUsage(owner.conversationId)
        if (!currentRemoteJournal(owner)) return false
        _uiState.update { state -> if (!currentRemoteJournal(owner)) state else state.applyCanonicalContextUsage(usage) }
        finalizeResponse(owner.conversationId)
        presentSealedRunResult(owner.conversationId,owner.terminalResult)
        return true
    }

    private suspend fun applyRemoteJournal(through: JsonObject, owner: com.nola.data.local.AndroidJournalTurn) {
        require(remoteSubmissionAdmitted) { "Journal preceded source submission admission" }
        val transport = checkNotNull(remoteJournalTransport)
        val parts = withContext(Dispatchers.IO) {
            assistantJournal.receive(through, owner, transport) { currentRemoteJournal(owner) }
            assistantJournal.displayParts(through)
        }
        if (!currentRemoteJournal(owner)) return
        remoteObservationInitialKey = owner.runId?.let {
            com.nola.data.remote.api.RemoteRunKey(owner.conversationId, it, owner.assistantMessageId)
        }
        val messageId = through.getValue("identity").jsonObject.getValue("assistant_message_id").jsonPrimitive.content
        var projection = checkNotNull(remoteJournalProjection)
        var admittedMessages: List<ConversationMessage> = emptyList()
        if (projection.messages.none { it.messageId == messageId }) {
            projection = withContext(Dispatchers.IO) { conversationRepo.getProjection(owner.conversationId) }
            if (!currentRemoteJournal(owner)) return
            remoteJournalProjection = projection
            admittedMessages = CanonicalConversationProjector.project(projection)
        }
        val source = checkNotNull(projection.messages.find { it.messageId == messageId })
        val presented = CanonicalConversationProjector.project(projection.copy(messages = listOf(source.copy(parts = parts)))).single()
        _uiState.update { state ->
            if (!currentRemoteJournal(owner)) state else {
                val admissions = if (admittedMessages.isEmpty()) listOf(presented) else admittedMessages
                val messages = CanonicalConversationProjector.mergeJournalMessage(state.messages, admissions, presented)
                if (messageId != owner.assistantMessageId) state.copy(messages = messages)
                else state.copy(messages = messages, journalResponse = presented, currentResponse = presented.text,
                    thinking = decodeAgentThinkingFromMeta(presented.meta), toolEvents = decodeHostToolEventsFromMeta(presented.meta))
            }
        }
    }

    private fun JsonElement?.toolArguments(): Map<String, Any> =
        (this as? JsonObject)?.mapValues { (_, value) ->
            (value as? JsonPrimitive)?.contentOrNull ?: value.toString()
        }.orEmpty()

    private fun JsonElement?.toolPreview(): String? =
        this?.toString()?.takeIf { it.isNotBlank() && it != "null" && it != "{}" }

    private fun v2PermissionRequest(
        id: String,
        sessionId: String,
        tool: String,
        reason: String,
        arguments: JsonElement?,
        allowSessionGrant: Boolean,
        suggestedPrefix: String?,
        targetPreview: String? = null,
        safeReviewText: String? = null,
        supportsIntervention: Boolean = false,
        riskLevel: String? = null,
    ): HostAgentPermissionRequest {
        val label = tool.ifBlank { "tool" }
        val detail = targetPreview?.takeIf { it.isNotBlank() }
            ?: reason.takeIf { it.isNotBlank() }
            ?: arguments.toolPreview()
        return HostAgentPermissionRequest(
            id = id,
            sessionId = sessionId,
            toolName = label,
            args = arguments.toolArguments(),
            reason = reason,
            message = reason.ifBlank { label },
            allowConversation = allowSessionGrant,
            suggestedPrefix = suggestedPrefix,
            safeReviewText = safeReviewText ?: detail?.let { "$label: $it" } ?: label,
            supportsIntervention = supportsIntervention,
            riskLevel = riskLevel,
            targetPreview = targetPreview?.trim()?.takeIf { it.isNotEmpty() },
        )
    }

    private fun enqueueHostPermission(request: HostAgentPermissionRequest) {
        permissionSession.enqueueHostRequest(request)
        val queued = permissionSession.hostRequests()
        _uiState.update { state ->
            state.copy(
                hostPermissionQueue = queued,
                processingState = ProcessingState.Streaming,
                thinkingFinished = true,
            )
        }
    }

    private fun reconcileRuntimeSnapshot(state: ChatUiState, convId: String, snapshot: com.nola.data.local.ConversationRuntimeSnapshot): ChatUiState {
        val live = when (snapshot.phase) {
            ConversationPhase.IDLE, ConversationPhase.FAILED -> null
            ConversationPhase.RUNNING, ConversationPhase.WAITING_INTERACTION, ConversationPhase.CANCELLING -> snapshot.liveTurn
        }
        val processing = when {
            state.processingState != ProcessingState.Idle -> state.processingState
            snapshot.phase == ConversationPhase.WAITING_INTERACTION -> ProcessingState.Streaming
            snapshot.phase != ConversationPhase.RUNNING -> ProcessingState.Idle
            !live?.text.isNullOrEmpty() -> ProcessingState.Streaming
            !live?.reasoning.isNullOrEmpty() -> ProcessingState.ParsingThinking
            else -> ProcessingState.BuildingContext
        }
        val error = if (snapshot.phase == ConversationPhase.FAILED && state.error == null) {
            snapshot.lastErrorDetail?.userMessage?.takeIf(String::isNotBlank) ?: snapshot.lastError?.takeIf(String::isNotBlank)
        } else state.error
        val toolEvents = if (live == null || live.toolCalls.isEmpty() ||
            (!state.activeTurnId.isNullOrBlank() && live.runId.isNotBlank() && live.runId != state.activeTurnId)) {
            state.toolEvents
        } else {
            // A connecting client can see an earlier journal followed by an already
            // finished snapshot. Keep the Core order and never reopen a finished call.
            val calls = state.toolEvents.associateByTo(linkedMapOf()) { it.id }
            for (record in live.toolCalls) {
                val previous = calls[record.callId]
                if (previous == null || previous.hasUnfinishedStatus() || previous.status == "unknown") {
                    calls[record.callId] = runtimeToolCallToHostEvent(record)
                }
            }
            calls.values.toList()
        }
        val tokens = live?.usage?.takeIf { state.contextTokens == 0 && it.usageReported }?.let { (it.inputTokens + it.outputTokens).toInt().coerceAtLeast(0) }
        var next = state.copy(
            queuedMessages = snapshot.queuedMessages,
            activeTurnId = state.activeTurnId ?: snapshot.activeRunId?.takeIf(String::isNotBlank),
            processingState = processing, error = error,
            currentResponse = state.currentResponse.ifEmpty { live?.text.orEmpty() },
            thinking = state.thinking.ifEmpty { live?.reasoning.orEmpty() },
            replyProgress = live?.takeIf {
                (state.activeTurnId == null || it.runId == state.activeTurnId) &&
                    (state.currentResponse.isEmpty() || state.currentResponse == it.text) &&
                    (state.thinking.isEmpty() || state.thinking == it.reasoning)
            }?.replyProgress,
            toolEvents = toolEvents,
            contextTokens = tokens ?: state.contextTokens,
            contextUsage = if (tokens != null && tokens > 0 && state.contextMaxTokens > 0) (tokens.toFloat() / state.contextMaxTokens).coerceIn(0f, 1f) else state.contextUsage,
        )
        val pendingApprovals = snapshot.pendingApprovals().filter { it == snapshot.pendingInteractions.firstOrNull() }
        if (pendingApprovals.isNotEmpty()) {
            val shown = buildSet { next.hostPermissionQueue.forEach { add(it.id) }; next.agentPermissionRequest?.requestId?.let(::add); permissionSession.hostRequests().forEach { add(it.id) } }
            var enqueued = false
            for (p in pendingApprovals) {
                if (p.requestId in shown) continue
                // The runtime redacts approval arguments before registration. Its target preview
                // can end mid-command, so it cannot replace the review payload after reconnect.
                val tool = p.toolName.orEmpty()
                val review = if (AndroidExecutionStage.isCommand(tool)) p.arguments.toolPreview().orEmpty() else null
                val req = v2PermissionRequest(
                    p.requestId, next.v2SessionId?.takeIf(String::isNotBlank) ?: p.conversationId.ifBlank { convId },
                    tool, p.reason.orEmpty(), p.arguments, p.allowSessionGrant ?: false, p.suggestedPrefix, p.targetPreview,
                    safeReviewText = review, riskLevel = p.riskLevel,
                )
                permissionSession.enqueueHostRequest(req); enqueued = true
            }
            if (enqueued) next = next.copy(hostPermissionQueue = permissionSession.hostRequests(), processingState = ProcessingState.Streaming, thinkingFinished = true)
        }
        val pendingQuestions = snapshot.pendingQuestions().filter { it == snapshot.pendingInteractions.firstOrNull() }
        if (pendingQuestions.isNotEmpty()) {
            val shownQ = next.userQuestionQueue.mapTo(mutableSetOf()) { it.requestId }
            for (p in pendingQuestions) {
                if (p.requestId !in shownQ) next = enqueueV2UserQuestion(next, V2UserQuestionPrompt(
                    p.requestId, next.v2SessionId?.takeIf(String::isNotBlank) ?: p.conversationId.ifBlank { convId }, p.question.orEmpty(), p.options))
            }
        }
        return next
    }

    private fun runtimeToolCallToHostEvent(record: com.nola.data.local.RuntimeToolCallRecord) = HostAgentToolEvent(
        id = record.callId, toolName = record.name.ifBlank { "tool" }, args = record.arguments.toolArguments(),
        argsPreview = record.arguments.toolPreview().orEmpty(),
        status = if (record.cancelled) "cancelled" else record.status.ifBlank { "unknown" },
        resultSummary = record.summary.takeIf(String::isNotBlank), error = record.isError,
    )

    private fun withDisplayedSession(block: () -> Unit) {
        if (runRegistry.current == null) {
            runRegistry.find(composerDrafts.ownerKey(displayedState.value.conversationId))?.let { runRegistry.enter(it, block) }
            return
        }
        block()
    }

    private fun JsonObject.optNonBlank(vararg keys: String): String? =
        keys.firstNotNullOfOrNull { (this[it] as? JsonPrimitive)?.contentOrNull?.takeIf { s -> s.isNotBlank() } }

    private fun upsertV2UiSurface(surfaces: List<JsonObject>, snapshot: JsonObject): List<JsonObject> {
        fun surfaceIdOf(obj: JsonObject) = obj.optNonBlank("surface_id") ?: (obj["identity"] as? JsonObject)?.optNonBlank("surface_id")
        val surfaceId = surfaceIdOf(snapshot) ?: return surfaces + snapshot
        val index = surfaces.indexOfFirst { surfaceIdOf(it) == surfaceId }
        if ((snapshot["phase"] as? JsonPrimitive)?.contentOrNull?.equals("deleted", ignoreCase = true) == true) {
            return if (index < 0) surfaces else surfaces.toMutableList().also { it.removeAt(index) }
        }
        return if (index < 0) surfaces + snapshot else surfaces.toMutableList().also { it[index] = snapshot }
    }

    private suspend fun handleAgentEvent(event: SseEvent, convId: String) {
        if (event is SseEvent.SubmissionReceipt) {
            val configuration = checkNotNull(remoteObservationConfiguration)
            if (remoteSubmissionIntent != null) acceptRemoteSubmissionReceipt(event.receipt, configuration)
            else {
                val owner = checkNotNull(remoteJournalTurn); val loadGeneration = conversationLoads.currentGeneration()
                val receipt = com.nola.data.remote.api.decodeObservedSubmissionReceipt(event.receipt, configuration.expectedHostId, configuration.clientId,
                    com.nola.data.remote.api.RemoteRunKey(convId, checkNotNull(owner.runId), owner.assistantMessageId))
                withContext(Dispatchers.IO) { conversationRepo.adoptObservedRemoteRun(receipt) }
                if (!isExecutionCurrent(loadGeneration) || !currentRemoteJournal(owner)) return
                remoteSubmissionAdmitted = true; remoteAdmissionReceipt = receipt
            }
            return
        }
        if (!remoteSubmissionAdmitted && event !is SseEvent.V2) {
            if (event is SseEvent.Error) _uiState.update { it.copy(error = if (mainExpertRequiresTools(event.code)) context.getString(R.string.expert_main_requires_tools) else event.message, processingState = ProcessingState.BuildingContext) }
            else if (event is SseEvent.AssistantJournal || event is SseEvent.AssistantTerminal || event is SseEvent.PermissionRequest) error("Remote event preceded source submission admission")
            return
        }
        ensureTraceSession(convId).fromSse(event)?.let { applyTraceEvent(it) }
        val isDisplayed: () -> Boolean = { composerDrafts.ownerKey(displayedState.value.conversationId) == executionSession.ownerKey }
        if (_uiState.value.modelRetry != null && (event is SseEvent.V2TextDelta || event is SseEvent.V2ReasoningDelta || event is SseEvent.V2Tool ||
                event is SseEvent.V2TurnCompleted || event is SseEvent.Error)) _uiState.update { it.copy(modelRetry = null) }
        when (event) {
            is SseEvent.SubmissionReceipt, is SseEvent.Trace -> Unit
            is SseEvent.V2ModelRetry -> _uiState.update { it.copy(modelRetry = event.message) }
            is SseEvent.CoreProjectionHint -> require(event.conversationId == convId)
            is SseEvent.ContextUsageChanged -> {
                val owner = checkNotNull(remoteJournalTurn); val loadGeneration = conversationLoads.currentGeneration()
                require(event.envelope["session_id"]?.jsonPrimitive?.content == convId)
                val transport = remoteJournalTransport
                if (transport != null) {
                    withContext(Dispatchers.IO) { assistantJournal.receiveContextUsage(owner, transport, current = { currentRemoteJournal(owner) && isExecutionCurrent(loadGeneration) }) }
                    if (!currentRemoteJournal(owner) || !isExecutionCurrent(loadGeneration)) return
                    val projection = withContext(Dispatchers.IO) { conversationRepo.getProjection(convId) }
                    if (!currentRemoteJournal(owner) || !isExecutionCurrent(loadGeneration)) return
                    remoteJournalProjection = projection
                    _uiState.update { s -> if (!currentRemoteJournal(owner)) s else s.applyCanonicalContextUsage(projection.contextUsage) }
                } else {
                    val used = (event.envelope["used_tokens"] ?: event.envelope["total_tokens"] ?: event.envelope["tokens"])?.jsonPrimitive?.longOrNull
                    val limit = (event.envelope["window_tokens"] ?: event.envelope["max_tokens"])?.jsonPrimitive?.longOrNull
                    if (used != null && limit != null && limit > 0L) {
                        val usedInt = used.coerceIn(0, Int.MAX_VALUE.toLong()).toInt(); val limitInt = limit.coerceIn(1, Int.MAX_VALUE.toLong()).toInt()
                        val fraction = (usedInt.toFloat() / limitInt.toFloat()).coerceIn(0f, 1f)
                        _uiState.update { s ->
                            if (!currentRemoteJournal(owner)) s else s.copy(
                                contextTokens = usedInt, contextMaxTokens = limitInt, contextUsage = fraction,
                                contextUsageDetail = (s.contextUsageDetail ?: com.nola.domain.model.ContextUsage(usedInt, limitInt, fraction * 100f, com.nola.domain.model.ContextBreakdown()))
                                    .copy(totalTokens = usedInt, maxTokens = limitInt, usagePercent = fraction * 100f),
                            )
                        }
                    }
                }
            }
            is SseEvent.AssistantJournal -> {
                val owner = checkNotNull(remoteJournalTurn)
                require(event.envelope["source_host_id"]?.jsonPrimitive?.content == owner.hostId && event.envelope["session_id"]?.jsonPrimitive?.content == convId)
                applyRemoteJournal(event.envelope.getValue("through").jsonObject, owner)
                followRemoteWork(convId)
            }
            is SseEvent.AssistantTerminal -> {
                val owner = checkNotNull(remoteJournalTurn)
                require(event.envelope["source_host_id"]?.jsonPrimitive?.content == owner.hostId && event.envelope["session_id"]?.jsonPrimitive?.content == convId)
                val candidate = event.envelope.getValue("run_id").jsonPrimitive.content
                require(owner.runId == null || candidate == owner.runId)
                verifyRemoteTerminal(owner, event.envelope.getValue("seal_digest").jsonPrimitive.content, candidate)
            }
            is SseEvent.V2SessionStarted -> {
                executionSession.v2DeltaCoalescer.reset(); retireSubmittedDraft()
                _uiState.update { it.copy(v2SessionId = event.sessionId.takeIf(String::isNotBlank) ?: convId,
                    processingState = ProcessingState.Streaming, error = null, replyProgress = null) }
            }
            is SseEvent.V2TextDelta -> executionSession.v2DeltaCoalescer.appendText(event.delta, executionScope, _uiState, _streamingState, isDisplayed)
            is SseEvent.V2ReasoningDelta -> executionSession.v2DeltaCoalescer.appendReasoning(event.delta, executionScope, _uiState, _streamingState, isDisplayed)
            is SseEvent.V2Tool -> {
                executionSession.v2DeltaCoalescer.flush(_uiState)
                executionSession.v2DeltaCoalescer.checkpoint(_uiState.value.thinking.length)
                val fin = event as? SseEvent.V2ToolFinished
                if (fin != null) followRemoteWork(convId)
                val callId = event.callId.ifBlank { UUID.randomUUID().toString() }
                val args = (event as? SseEvent.V2ToolStarted)?.arguments
                _uiState.update { state ->
                    val previous = state.toolEvents.firstOrNull { it.id == callId }
                    val toolEvent = (previous ?: HostAgentToolEvent(callId, event.name.ifBlank { "tool" })).copy(
                        args = args?.toolArguments() ?: previous?.args.orEmpty(),
                        argsPreview = args.toolPreview() ?: previous?.argsPreview.orEmpty(),
                        status = when {
                            fin == null -> "running"
                            fin.cancelled -> "cancelled"
                            fin.isError -> "error"
                            else -> "done"
                        },
                        resultSummary = fin?.summary?.takeIf(String::isNotBlank), error = fin?.isError == true,
                        fullOutputRef = fin?.fullOutputRef ?: previous?.fullOutputRef,
                    )
                    state.copy(
                        toolEvents = upsertHostToolEvent(state.toolEvents, toolEvent),
                        processingState = ProcessingState.Streaming,
                        replyProgress = (state.replyProgress ?: ReplyProgress(null, 0)).atTool(state.currentResponse),
                        thinkingFinished = true,
                    )
                }
            }
            is SseEvent.V2Compacted -> {
                executionSession.v2DeltaCoalescer.flush(_uiState)
                // A paired journal already renders the status in its owning assistant message.
                if (remoteJournalTurn == null) {
                    val summary = context.compactionLabel(event.tokensBefore, event.tokensAfter, event.summary)
                    _uiState.update { it.copy(v2CompactionSummary = summary) }
                }
            }
            is SseEvent.V2UiSurface -> {
                executionSession.v2DeltaCoalescer.flush(_uiState)
                _uiState.update { it.copy(v2UiSurfaces = upsertV2UiSurface(it.v2UiSurfaces, event.snapshot), processingState = ProcessingState.Streaming) }
            }
            is SseEvent.V2PermissionRequested -> {
                executionSession.v2DeltaCoalescer.flush(_uiState)
                enqueueHostPermission(v2PermissionRequest(event.requestId.ifBlank { UUID.randomUUID().toString() }, _uiState.value.v2SessionId?.takeIf(String::isNotBlank) ?: convId,
                    event.tool, event.reason, event.arguments, event.allowSessionGrant, event.suggestedPrefix, event.targetPreview, safeReviewText = event.safeReviewText, supportsIntervention = event.supportsIntervention, riskLevel = event.riskLevel))
            }
            is SseEvent.V2PermissionResolved -> {
                val rid = event.requestId.trim()
                if (rid.isNotEmpty()) {
                    permissionSession.removeHostRequest(rid)
                    _uiState.update { state ->
                        val next = state.hostPermissionQueue.filterNot { it.id == rid }
                        if (next.size == state.hostPermissionQueue.size) state else state.copy(hostPermissionQueue = next)
                    }
                }
            }
            is SseEvent.V2UserQuestion -> {
                executionSession.v2DeltaCoalescer.flush(_uiState)
                _uiState.update { enqueueV2UserQuestion(it, V2UserQuestionPrompt(event.requestId, _uiState.value.v2SessionId?.takeIf(String::isNotBlank) ?: convId, event.question, event.options)) }
            }
            is SseEvent.V2UserQuestionResolved -> {
                val rid = event.requestId.trim()
                if (rid.isNotEmpty()) {
                    _uiState.update { state ->
                        val next = state.userQuestionQueue.filterNot { it.requestId == rid }
                        if (next.size == state.userQuestionQueue.size) state else state.copy(userQuestionQueue = next)
                    }
                }
            }
            is SseEvent.V2StreamReset -> {
                // The Core retry discards only the uncommitted model attempt.
                // Keep both strings at the same tool boundary, even off-screen.
                val reasoningLength = executionSession.v2DeltaCoalescer.resetForRetry()
                _uiState.update { state ->
                    val checkpoint = state.replyProgress ?: ReplyProgress(null, 0)
                    state.copy(
                        currentResponse = state.currentResponse.take(checkpoint.textBeforeToolsUtf16),
                        thinking = state.thinking.take(reasoningLength),
                        thinkingFinished = true,
                        replyProgress = checkpoint.copy(activeReasoningStartUtf16 = null),
                    )
                }
                if (isDisplayed()) syncDisplayedStreamingState(_uiState.value)
            }
            is SseEvent.V2ExpertReply -> {
                executionSession.v2DeltaCoalescer.flush(_uiState)
                val cur = _uiState.value; val parentUserMsgId = cur.messages.lastOrNull { it.role == ChatRole.user }?.id
                if (parentUserMsgId != null) {
                    conversationExpertReplies.update { projectV2ExpertReply(it, convId, parentUserMsgId, cur.activeTurnId, event) }
                    _uiState.update { it.copy(processingState = ProcessingState.Streaming, thinkingFinished = true) }
                } else if (event.content.isNotBlank()) {
                    val header = event.expertName.ifBlank { event.expertId }.takeIf(String::isNotBlank)
                    val formatted = if (header != null) "### @$header\n\n${event.content}" else event.content
                    _uiState.update { it.copy(currentResponse = if (it.currentResponse.isBlank()) formatted else "${it.currentResponse}\n\n$formatted", processingState = ProcessingState.Streaming, thinkingFinished = true) }
                }
            }
            is SseEvent.V2TaskSnapshot -> if (event.conversationId == convId && event.cursor > 0L) remoteTaskObservation.advance(event.cursor)
            is SseEvent.V2TaskEvent -> if (event.conversationId == convId && event.seq > 0L) remoteTaskObservation.advance(event.seq)
            is SseEvent.V2TurnCompleted -> {
                executionSession.v2DeltaCoalescer.flush(_uiState); executionSession.v2DeltaCoalescer.reset(); executionSession.v2TurnCompleted = true
                permissionSession.clear()
                val resolvedSessionId = event.sessionId.takeIf(String::isNotBlank)
                _uiState.update { state ->
                    val finalTools = finalizeRunningToolEvents(state.toolEvents, if (event.cancelled) "cancelled" else "unknown")
                    completeV2TurnState(state.copy(toolEvents = finalTools, replyProgress = event.replyProgress), convId, resolvedSessionId, event.finalText,
                        "${UUID.randomUUID()}:assistant", System.currentTimeMillis())
                }
                resolvedSessionId?.let { remoteId -> remoteObservationConfiguration?.let { rememberHostSession(it.expectedHostId, convId, remoteId, _uiState.value.messages) } }
                executionSession.permissionSourceUnconfirmed = false; refreshPermissionOwnerProjection(executionSession)
            }
            is SseEvent.TurnLifecycle -> {
                val owner = remoteJournalTurn
                if (owner != null && event.envelope["session_id"]?.jsonPrimitive?.content == convId && event.envelope["type"]?.jsonPrimitive?.content != "turn_started") verifyRemoteTerminal(owner)
            }
            is SseEvent.TaskProjection -> applyRemoteTaskProjection(event)
            is SseEvent.TaskStreamCheckpoint -> if (event.conversationId == convId) remoteTaskObservation.advance(event.cursor)
            is SseEvent.PermissionRequest -> {
                val cfg = remoteObservationConfiguration
                val next = acceptHostPermissionEvent(_uiState.value, event, convId, cfg?.expectedHostId, cfg?.clientId, System.currentTimeMillis() / 1_000L)
                    ?: run { _uiState.update { it.copy(error = context.getString(R.string.chat_error_host_permission_identity_mismatch)) }; return }
                permissionSession.setHostRequests(next.hostPermissionQueue); _uiState.value = next
            }
            is SseEvent.DeviceToolRequest -> {
                val cfg = remoteObservationConfiguration; val activeRemoteId = _uiState.value.v2SessionId?.takeIf(String::isNotBlank)
                val matches = event.sessionId == convId || (activeRemoteId != null && event.sessionId == activeRemoteId)
                if (cfg == null || cfg.expectedHostId != event.hostId || cfg.clientId != event.clientId || !matches || event.protocolVersion != 1 || event.nonce.isBlank() || event.expiresAt < System.currentTimeMillis() / 1_000L) {
                    _uiState.update { it.copy(error = context.getString(R.string.chat_error_host_permission_identity_mismatch)) }; return
                }
                permissionSession.putDeviceToolRequest(event)
                enqueueHostPermission(HostAgentPermissionRequest(
                    allowConversation = false, id = event.id, toolName = event.toolName, args = event.args, match = event.capability,
                    reason = context.getString(R.string.chat_permission_hybrid_request_reason),
                    message = context.getString(R.string.chat_permission_hybrid_run_format, BuiltinToolNames.label(event.toolName, null, context.resources.configuration.locales[0]) ?: event.toolName),
                    nonce = event.nonce, hostId = event.hostId, clientId = event.clientId, sessionId = event.sessionId,
                    expiresAt = event.expiresAt, protocolVersion = event.protocolVersion, deviceBridge = true,
                ))
            }
            is SseEvent.Error -> {
                executionSession.v2DeltaCoalescer.flush(_uiState)
                _uiState.update { it.copy(error = if (mainExpertRequiresTools(event.code)) context.getString(R.string.expert_main_requires_tools) else event.message) }
            }
        }
    }

    internal suspend fun parseDocumentAttachmentOnHost(
        filename: String,
        mimeType: String,
        bytes: ByteArray,
    ): String? = withContext(Dispatchers.IO) {
        val host = prefs.webHostConfiguration() ?: return@withContext null
        val configuration = buildHostConfig(host)
        runCatching {
            webAgentProvider.parseDocumentAttachment(filename = filename, mimeType = mimeType, bytes = bytes, configuration = configuration)
        }.getOrNull()
    }

    private fun permissionHostConfiguration(): WebAgentProvider.Config? {
        val configuration = remoteObservationConfiguration
        if (configuration == null) {
            _uiState.update { it.copy(error = context.getString(R.string.chat_error_web_host_not_configured)) }
        }
        return configuration
    }

    fun provideHostPermissionInstruction(requestId: String, instruction: String) = withDisplayedSession {
        val request = permissionSession.findHostRequest(requestId) ?: return@withDisplayedSession
        val configuration = permissionHostConfiguration() ?: return@withDisplayedSession
        if (!request.supportsIntervention || request.deviceBridge || !permissionSession.beginInstruction(request.id)) return@withDisplayedSession
        val payload = runCatching { hostPermissionInstructionPayload(request, instruction) }.getOrElse {
            permissionSession.finishInstruction(request.id)
            _uiState.update { state -> state.copy(error = it.message) }; return@withDisplayedSession
        }
        executionScope.launch {
            try {
                webAgentProvider.submitHostPermissionDecision(payload, configuration)
                if (permissionSession.findHostRequest(request.id) != null) {
                    permissionSession.removeHostRequest(request.id)
                    val remaining = permissionSession.hostRequests()
                    _uiState.update { it.copy(hostPermissionQueue = remaining) }
                }
            } catch (error: Exception) {
                if (error is kotlinx.coroutines.CancellationException) throw error
                if (permissionSession.findHostRequest(request.id) != null) _uiState.update { it.copy(error = error.message) }
            } finally {
                permissionSession.finishInstruction(request.id)
            }
        }
    }

    fun provideLocalPermissionInstruction(requestId: String, instruction: String) = withPermissionOwner(requestId) {
        val request = _uiState.value.agentPermissionRequest ?: return@withPermissionOwner
        if (request.requestId != requestId || permissionSession.hasDeviceToolRequest(request.requestId) || !permissionSession.beginInstruction(request.requestId)) return@withPermissionOwner
        val text = runCatching { com.nola.core.normalizedPermissionInstruction(request.requestId, request.permissionInstructions, instruction) }.getOrElse {
            permissionSession.finishInstruction(request.requestId)
            _uiState.update { state -> state.copy(error = it.message) }; return@withPermissionOwner
        }
        completeLocalAgentPermission(AndroidAgentPermissionDecision(request.requestId,
            com.nola.core.AndroidAgentPermissionUserDecision.ProvideInstruction, instruction = text))
    }

    fun resolvePermission(requestId: String, allow: Boolean, rememberForConversation: Boolean = false, allowAlways: Boolean = false) = withDisplayedSession {
        val request = permissionSession.findHostRequest(requestId) ?: return@withDisplayedSession
        if (permissionSession.isSubmittingInstruction(requestId)) return@withDisplayedSession
        val configuration = permissionHostConfiguration() ?: return@withDisplayedSession
        permissionSession.removeHostRequest(requestId)
        _uiState.update { it.copy(hostPermissionQueue = permissionSession.hostRequests()) }
        if (request.deviceBridge) {
            val deviceRequest = permissionSession.deviceToolRequest(request.id) ?: return@withDisplayedSession
            fun completeBridge(id: String, granted: Boolean) = completeBridgeDevicePermission(AndroidAgentPermissionDecision(
                id, if (granted) com.nola.core.AndroidAgentPermissionUserDecision.AllowOnce else com.nola.core.AndroidAgentPermissionUserDecision.Deny))
            if (!allow) { completeBridge(deviceRequest.id, false); return@withDisplayedSession }
            val platformRequest = AndroidAgentPermissionRequest(
                allowConversation = false, requestId = deviceRequest.id, callId = deviceRequest.id, toolName = deviceRequest.toolName,
                capability = deviceRequest.capability, authorization = "agent_approval", allowsInstruction = false,
                rationale = request.reason, scope = deviceRequest.args.entries.joinToString(limit = 6) { "${it.key}=${it.value}" },
            )
            val stateSnapshot = _uiState.value
            executionScope.launch {
                val bridgePlan = stateSnapshot.conversationId?.let { localToolPlan(it, stateSnapshot) }
                if (bridgePlan == null || !agentPermissionBroker.bindPermissionRequest(platformRequest, bridgePlan)) { completeBridge(platformRequest.requestId, false); return@launch }
                when (val action = agentPermissionBroker.actionFor(platformRequest, userApproved = true)) {
                    is AndroidAgentPermissionAction.Immediate -> completeBridge(action.requestId, action.allow)
                    is AndroidAgentPermissionAction.Unavailable -> completeBridge(action.requestId, false)
                    else -> _uiState.update { it.copy(agentPermissionRequest = platformRequest, agentPermissionAction = action) }
                }
            }
            return@withDisplayedSession
        }
        val isV2Permission = request.nonce == null
        val ownerConversationId = _uiState.value.conversationId
        val targetConversationId = _uiState.value.v2SessionId?.takeIf(String::isNotBlank) ?: request.sessionId?.takeIf(String::isNotBlank) ?: ownerConversationId.orEmpty()
        executionScope.launch {
            try {
                _uiState.update { it.copy(processingState = ProcessingState.Streaming, error = null) }
                if (ownerConversationId != null) continuity.ensureWritable(ownerConversationId)
                if (isV2Permission) {
                    val scope = when { !allow -> "once"; allowAlways -> "always"; rememberForConversation -> "session"; else -> "once" }
                    webAgentProvider.v2RespondPermission(targetConversationId, request.id, allow, scope, configuration)
                } else {
                    webAgentProvider.submitHostPermissionDecision(hostPermissionDecisionPayload(request, allow, rememberForConversation, allowAlways), configuration)
                }
                traceCoordinator.permissionResolved(request.id, request.toolName, allow)?.let { applyTraceEvent(it) }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                val errMsg = e.message?.takeIf(String::isNotBlank) ?: context.getString(R.string.chat_agent_error)
                if (isTerminalPermissionResolutionError(e)) {
                    val remaining = permissionSession.hostRequests()
                    _uiState.update { if (ownerConversationId == null || it.conversationId == ownerConversationId) it.copy(hostPermissionQueue = remaining, error = errMsg) else it }
                } else restoreFailedHostPermissionIfCurrent(_uiState, permissionSession, request, targetConversationId, ownerConversationId, errMsg)
            }
        }
    }

    fun respondToV2UserQuestion(requestId: String, answer: String?) = withDisplayedSession {
        val configuration = remoteObservationConfiguration ?: webAgentProvider.config
        val targetStateFlow = _uiState
        executionScope.launch {
            submitV2UserQuestionResponse(
                requestId = requestId, answer = answer, stateFlow = targetStateFlow, hasConfiguration = configuration != null,
                missingConfigMessage = context.getString(R.string.chat_error_web_host_not_configured),
                fallbackErrorMessage = context.getString(R.string.chat_agent_error),
                submitRemote = { targetId, id, response ->
                    targetStateFlow.value.conversationId?.let { continuity.ensureWritable(it) }
                    webAgentProvider.v2RespondUserInput(targetId, id, response, requireNotNull(configuration))
                },
            )
        }
    }

    suspend fun submitV2UiInteraction(conversationId: String, interaction: JsonObject): JsonObject {
        val (configuration, targetConversationId) = withContext(Dispatchers.Main.immediate) {
            val session = runRegistry.current ?: runRegistry.find(composerDrafts.ownerKey(conversationId))
            if (session != null) runRegistry.enter(session) {
                (remoteObservationConfiguration ?: webAgentProvider.config ?: error(context.getString(R.string.chat_error_web_host_not_configured))) to
                    (_uiState.value.v2SessionId?.takeIf(String::isNotBlank) ?: conversationId)
            } else {
                (webAgentProvider.config ?: error(context.getString(R.string.chat_error_web_host_not_configured))) to
                    (displayedState.value.takeIf { it.conversationId == conversationId }?.v2SessionId?.takeIf(String::isNotBlank) ?: conversationId)
            }
        }
        continuity.ensureWritable(conversationId)
        val result = withContext(Dispatchers.IO) { webAgentProvider.v2SubmitUiInteraction(targetConversationId, interaction, configuration) }
        val payloadObj = (result["result"] as? JsonObject) ?: result
        val updatedSnapshot = payloadObj["snapshot"] as? JsonObject
        val receiptObj = payloadObj["receipt"] as? JsonObject
        val nestedInteraction = interaction["interaction"] as? JsonObject
        val committed = payloadObj.optNonBlank("status")?.equals("committed", ignoreCase = true) == true
        val actionId = payloadObj.optNonBlank("actionId", "action_id") ?: receiptObj?.optNonBlank("action_id")
            ?: interaction.optNonBlank("action_id") ?: (nestedInteraction?.get("action") as? JsonObject)?.optNonBlank("action_id")
        val followUp = if (committed && actionId != null) {
            val summary = payloadObj.optNonBlank("summary") ?: actionId
            val surfaceId = interaction.optNonBlank("surface_id") ?: (updatedSnapshot?.get("identity") as? JsonObject)?.optNonBlank("surface_id")
                ?: (nestedInteraction?.get("identity") as? JsonObject)?.optNonBlank("surface_id")
            val uiActionPayload = payloadObj["uiAction"] as? JsonObject ?: buildJsonObject {
                put("actionId", JsonPrimitive(actionId)); surfaceId?.let { put("surfaceId", JsonPrimitive(it)) }; put("summary", JsonPrimitive(summary))
            }
            val followUpMeta = buildMap { put("nola.uiAction", uiActionPayload.toString()); put("nola.uiActionId", actionId); surfaceId?.let { put("nola.uiSurfaceId", it) } }
            val subId = receiptObj?.optNonBlank("queued_submission_id") ?: interaction.optNonBlank("submission_id") ?: UUID.randomUUID().toString().lowercase()
            Triple(summary, followUpMeta, uiActionPayload to subId)
        } else null
        if (updatedSnapshot != null || followUp != null) {
            withContext(Dispatchers.Main.immediate) {
                fun applyResult(sf: MutableStateFlow<ChatUiState>) {
                    if (sf.value.conversationId != conversationId && sf.value.v2SessionId != targetConversationId) return
                    updatedSnapshot?.let { snap -> sf.update { it.copy(v2UiSurfaces = upsertV2UiSurface(it.v2UiSurfaces, snap)) } }
                    followUp?.let { (summary, meta, pair) -> sendMessage(summary, messageMeta = meta, submissionIdentity = pair.second, uiAction = pair.first) }
                }
                val session = runRegistry.current ?: runRegistry.find(composerDrafts.ownerKey(conversationId))
                if (session != null) runRegistry.enter(session) { applyResult(_uiState) } else applyResult(displayedState)
            }
        }
        return result
    }

    private fun clearGenerationJobIfCurrent(job: Job?) {
        turnRuntime.clearGenerationIfCurrent(job)
    }

    private suspend fun retireSubmittedDraft(admittedMessage: ConversationMessage? = null) {
        val session = executionSession
        if (session.draftRetired) return
        session.submittedDraft?.let { composerDrafts.submitted(it) }
        session.draftRetired = true
        val queuedId = session.queuedMessageId ?: return
        val id = session.state.value.conversationId ?: return
        if (admittedMessage != null && admittedMessage.conversationId == id) {
            session.state.update { current ->
                if (current.conversationId != id || current.messages.any { it.id == admittedMessage.id }) current
                else current.copy(messages = current.messages + admittedMessage)
            }
        }
        // Updated Core consumes the item at admission. An older Host still
        // needs this idempotent removal. Either response returns the current queue.
        if (removeQueuedMessage(id, queuedId) == null) refreshQueue(session, id)
        if (session.state.value.queuedMessages.none { it.id == queuedId }) session.queuedMessageId = null
    }

    fun stopRecoveredDeviceRun(conversationId: String, runId: String) {
        fun ownsRecovery() = displayedState.value.let { state ->
            state.conversationId == conversationId && state.activeTurnId == runId &&
                state.processingState == ProcessingState.AwaitingRecovery && state.executionHostBinding == null &&
                state.currentModel?.source != ModelInfo.ModelSource.WebHost &&
                state.unknownEffectRecovery == null && state.pendingCommandId == null
        }
        if (!ownsRecovery()) return
        val session = runRegistry.find(composerDrafts.ownerKey(conversationId))
        if (session?.runtime?.agentTurnHandle() != null) {
            cancelGeneration(session.ownerKey, session.state.value.activeResponseId)
            return
        }
        launchCancellable(onError = { failure ->
            if (ownsRecovery()) displayedState.update { it.copy(error = failure.userMessage(R.string.chat_unknown_check_failed)) }
        }) {
            withContext(Dispatchers.IO) { agentTurnService.stopRecoveredRun(conversationId, runId) }
            if (ownsRecovery()) loadConversation(conversationId, background = false, reconcileNativeIntent = true)
        }
    }

    fun cancelGeneration(ownerKey: String, responseId: String?) {
        if (runRegistry.current == null) {
            val session = runRegistry.find(ownerKey)?.takeIf { it.state.value.activeResponseId == responseId } ?: return
            runRegistry.enter(session) { cancelGeneration(ownerKey, responseId) }; return
        }
        if (executionSession.ownerKey != ownerKey || _uiState.value.activeResponseId != responseId ||
            executionSession.stopRequest?.isActive == true) return
        val unconfirmed = context.getString(R.string.chat_stop_unconfirmed)
        executionSession.steerRequest?.cancel()
        executionSession.queuedHere.clear()
        executionSession.successorCancellationRequested = true
        _uiState.value.conversationId?.let { convId ->
            remoteUiWakeSuppressed.add(convId)
            if (remoteUiWakeConversation == convId) remoteUiWakeJob?.cancel()
        }
        if (!executionSession.dispatchStarted && remoteSubmissionIntent == null && _uiState.value.currentModel?.source != ModelInfo.ModelSource.WebHost) {
            val session = executionSession
            val visible = displayedState.value.activeResponseId == responseId
            session.runtime.cancelGeneration(); session.state.value = session.preparationBase
            if (visible) displayedState.value = session.preparationBase
            return
        }
        val direct = executionSession.directPrepared
        if (executionSession.directHostHistory && remoteSubmissionIntent == null) {
            val session = executionSession
            val configuration = remoteObservationConfiguration ?: run {
                session.runtime.cancelGeneration(); session.v2DeltaCoalescer.reset()
                session.permission.clear()
                session.state.update { it.withClearedInteractiveQueues(ProcessingState.Idle, unconfirmed, terminalToolStatus = "unknown") }
                return
            }
            val observed = session.state.value
            val local = observed.conversationId
            val run = observed.activeTurnId?.takeIf(String::isNotBlank)
            val remote = observed.v2SessionId?.takeIf(String::isNotBlank)
            val borrowed = local != null && continuity.owns(local)
            val observes = borrowed || !session.runtime.hasOutstandingGeneration()
            // Right between two replies nothing runs yet, and Stop means the message that is about to go.
            val hostSends = run == null && observed.queuedMessages.firstOrNull()?.hostSend == true
            if (local != null && remote != null && observes && (run != null && direct?.identity?.submissionId != run || hostSends)) {
                // The Host started this run by itself. Never fall back to conversation-wide
                // cancellation: the Host may already be on the next turn.
                fun sameTurn() = !session.retired && (!borrowed || continuity.owns(local)) &&
                    session.state.value.activeTurnId == run && session.state.value.activeResponseId == responseId
                session.stopRequest = launchCancellable(executionScope, onError = {
                    if (sameTurn()) session.state.update { it.copy(error = unconfirmed) }
                }) {
                    if (!sameTurn()) return@launchCancellable
                    check(webAgentProvider.webHostApi.stopHostRun(configuration, remote, run, borrowed))
                    // Leave the history observer attached until Core publishes the terminal state.
                }
                return
            }
            if (direct == null) {
                if (session.runtime.hasOutstandingGeneration() && !session.dispatchStarted) { session.runtime.cancelGeneration(); session.state.value = session.preparationBase }
                else session.state.update { it.copy(error = context.getString(R.string.chat_ui_host_submission_unknown)) }
                return
            }
            fun current() = !session.retired && session.directPrepared === direct &&
                session.state.value.activeResponseId == responseId
            session.stopRequest = launchCancellable(executionScope, onError = {
                if (current()) session.state.update { it.copy(error = unconfirmed,
                    toolEvents = finalizeRunningToolEvents(it.toolEvents, "unknown")) }
            }) {
                val digest = checkNotNull(direct.requestDigest)
                val result = webAgentProvider.submissionTransport(configuration)(remoteSubmissionReconciliationRequest(direct.identity, digest, cancel = true))
                val receipt = decodeRemoteSubmissionReceipt(result.getValue("result").jsonObject, direct.identity, digest)
                val admitted = receipt.phase == RemoteSubmissionPhase.Admitted
                if (!current()) return@launchCancellable
                val confirmed = if (admitted) webAgentProvider.cancelAdmittedSubmission(direct.identity, configuration)
                    else receipt.phase == RemoteSubmissionPhase.Cancelled
                if (!current()) return@launchCancellable
                check(confirmed) { unconfirmed }
                session.v2DeltaCoalescer.flush(session.state); session.v2DeltaCoalescer.reset()
                session.directHistoryJob?.cancel(); session.runtime.cancelGeneration(); session.permission.clear()
                session.state.update { cur ->
                    val hasPartial = cur.currentResponse.isNotBlank() || cur.thinking.isNotBlank() || cur.toolEvents.isNotEmpty() || cur.journalResponse != null
                    if (!admitted && !hasPartial) return@update session.preparationBase
                    val stopped = cur.withClearedInteractiveQueues(processingState = ProcessingState.Idle,
                        thinkingFinished = true, terminalToolStatus = "cancelled").copy(replyProgress = null)
                    // Retain the cancelled Host reply as a normal history row.
                    // A live-only placeholder disappears when the next turn begins.
                    if (local == null || responseId == null) stopped
                    else if (cur.journalResponse != null) stopped.completeAssistantTurn(cur.journalResponse)
                    else if (hasPartial) completeV2TurnState(stopped, local, remote, "", responseId, System.currentTimeMillis())
                    else stopped.resetTurnToIdle(thinkingFinished = true)
                }
                // Stop also holds what the computer would have sent next.
                if (local != null && session.state.value.queuedMessages.isNotEmpty()) refreshQueue(session, local)
            }
            return
        }
        val pending = remoteSubmissionIntent
        val capturedConfiguration = remoteObservationConfiguration?.copy()
        if (pending != null && !remoteSubmissionAdmitted && pending.phase !in setOf(RemoteSubmissionPhase.Rejected, RemoteSubmissionPhase.Cancelled)) {
            turnRuntime.cancelGeneration()
            fun restoreAbandoned(abandoned: RemoteSubmissionIntent) {
                remoteSubmissionIntent = abandoned; remoteConversationObserver.reset()
                val base = executionSession.preparationBase
                val visible = displayedState.value.activeResponseId == responseId
                _uiState.value = base; if (visible) displayedState.value = base
            }
            executionSession.stopRequest = executionScope.launch {
                try {
                    val durable = withContext(Dispatchers.IO) { conversationRepo.readRemoteSubmissionIntent(pending.identity.conversationId) }
                        ?: error("Submission cancellation requires its durable intent")
                    require(durable.identity == pending.identity) { "Submission authority changed" }
                    fun current() = _uiState.value.conversationId == pending.identity.conversationId && remoteSubmissionIntent?.identity == pending.identity
                    suspend fun abandonAndRestore(requireCancelled: Boolean = false) {
                        val abandoned = withContext(Dispatchers.IO) { conversationRepo.abandonPreparedRemoteSubmission(pending.identity) }
                        if (requireCancelled) require(abandoned.phase == RemoteSubmissionPhase.Cancelled && abandoned.requestDigest == null)
                        if (current()) restoreAbandoned(abandoned)
                    }
                    if (durable.requestDigest == null) abandonAndRestore(requireCancelled = true)
                    else {
                        val configuration = capturedConfiguration; val digest = checkNotNull(durable.requestDigest)
                        if (configuration == null) abandonAndRestore()
                        else {
                            val result = webAgentProvider.submissionTransport(configuration)(remoteSubmissionReconciliationRequest(durable.identity, digest, cancel = true)).getValue("result")
                            if (result is JsonObject) {
                                val receipt = decodeRemoteSubmissionReceipt(result, durable.identity, digest)
                                acceptRemoteSubmissionReceipt(result, configuration, durable)
                                if (receipt.phase == RemoteSubmissionPhase.Admitted &&
                                    !webAgentProvider.cancelAdmittedSubmission(durable.identity, configuration) && current()) {
                                    _uiState.update { it.copy(error = unconfirmed,
                                        toolEvents = finalizeRunningToolEvents(it.toolEvents, "unknown")) }
                                }
                            } else abandonAndRestore()
                        }
                    }
                } catch (c: CancellationException) { throw c }
                catch (failure: Exception) {
                    if (_uiState.value.conversationId == pending.identity.conversationId && remoteSubmissionIntent?.identity == pending.identity) {
                        val abandoned = runCatching { withContext(Dispatchers.IO) { conversationRepo.abandonPreparedRemoteSubmission(pending.identity) } }.getOrNull()
                        if (abandoned != null) restoreAbandoned(abandoned) else _uiState.update { it.copy(processingState = ProcessingState.Idle, error = failure.message) }
                    }
                }
            }
            return
        }
        val session = executionSession
        val state = session.state.value
        val convId = state.conversationId
        val usedWebHost = state.executionHostBinding != null || state.currentModel?.source == ModelInfo.ModelSource.WebHost
        val cancelIdentity = remoteAdmissionReceipt?.identity ?: pending?.takeIf { it.phase == RemoteSubmissionPhase.Admitted }?.identity
        val localTurnHandle = turnRuntime.agentTurnHandle()
        fun clearRequests() {
            session.state.value.agentPermissionRequest?.requestId?.let(launchedAgentPermissionTracker::clearIf)
            session.permission.clear()
            session.v2DeltaCoalescer.flush(session.state)
            session.v2DeltaCoalescer.reset()
        }
        if (localTurnHandle != null) {
            // The JNI journal publishes the actual outcome, including races with completion.
            localTurnHandle.requestCancellation("user_requested")
            clearRequests()
            session.state.update { it.withClearedInteractiveQueues() }
            return
        }
        if (!usedWebHost || convId == null) {
            session.runtime.cancelGeneration()
            clearRequests()
            session.state.update { it.withClearedInteractiveQueues(terminalToolStatus = "cancelled").copy(processingState = ProcessingState.Idle) }
            return
        }

        fun current() = !session.retired && session.state.value.conversationId == convId &&
            session.state.value.activeResponseId == responseId
        session.stopRequest = launchCancellable(executionScope, onError = {
            if (current()) session.state.update { it.copy(error = unconfirmed,
                toolEvents = finalizeRunningToolEvents(it.toolEvents, "unknown")) }
        }) {
            val config = capturedConfiguration ?: state.executionHostBinding?.let { resolveBoundHost(it) }
                ?: error(unconfirmed)
            if (!current()) return@launchCancellable
            // An admitted run must only be cancelled by its exact identity. Its journal remains
            // attached through the terminal event. Earlier hosts only support conversation stop.
            val confirmed = if (cancelIdentity != null) {
                check(cancelIdentity.conversationId == convId) { unconfirmed }
                webAgentProvider.cancelAdmittedSubmission(cancelIdentity, config)
            } else {
                val remoteId = state.v2SessionId?.takeIf(String::isNotBlank) ?: readHostSession(config.expectedHostId, convId) ?: convId
                if (!current()) return@launchCancellable
                webAgentProvider.v2CancelConversation(remoteId, config)
            }
            if (!current()) return@launchCancellable
            check(confirmed) { unconfirmed }
            clearRequests()
            if (cancelIdentity != null) {
                session.state.update { it.withClearedInteractiveQueues() }
            } else {
                session.runtime.cancelGeneration()
                session.directHistoryJob?.cancel()
                session.state.update { it.withClearedInteractiveQueues(ProcessingState.Idle, terminalToolStatus = "cancelled") }
            }
        }
    }

    private fun findTaskControl(taskId: String): com.nola.domain.projection.ConversationProjectionV1.Part.Task? =
        _uiState.value.messages.flatMap { it.canonicalParts }
            .filterIsInstance<com.nola.domain.projection.ConversationProjectionV1.Part.Task>()
            .lastOrNull { it.taskId == taskId }

    fun cancelAgentTask(ownerKey: String, taskId: String) {
        if (runRegistry.current == null) {
            runRegistry.find(ownerKey)?.let { runRegistry.enter(it) { cancelAgentTask(ownerKey, taskId) } }
            return
        }
        if (executionSession.ownerKey != ownerKey) return
        val state = _uiState.value
        val control = findTaskControl(taskId)?.takeIf { it.supportsCancellation } ?: return
        val parentRun = control.parentRunId?.takeIf { it.isNotBlank() } ?: return
        if (state.currentModel?.source == ModelInfo.ModelSource.WebHost && state.conversationId != null) {
            val configuration = remoteObservationConfiguration ?: return
            fun isCurrent() = _uiState.value.conversationId == state.conversationId &&
                executionSession.ownerKey == ownerKey && remoteObservationConfiguration == configuration
            executionScope.launch {
                runCatching { webAgentProvider.cancelAgentTask(state.conversationId, parentRun, taskId, configuration) }
                    .onSuccess { if (isCurrent()) observeRemoteAgentTasks(state.conversationId) }
                    .onFailure { error ->
                        if (error is kotlinx.coroutines.CancellationException) throw error
                        if (isCurrent()) updateChat { it.copy(error = error.message ?: context.getString(R.string.chat_agent_error)) }
                    }
            }
            return
        }
        updateChat { it.copy(error = context.getString(R.string.chat_task_control_unavailable)) }
    }

    private val remoteGuidanceMutex = kotlinx.coroutines.sync.Mutex()

    fun sendAgentTaskGuidance(ownerKey: String, taskId: String, message: String): kotlinx.coroutines.Deferred<Boolean> {
        fun unavailable() = kotlinx.coroutines.CompletableDeferred(false)
        if (runRegistry.current == null) {
            val owner = runRegistry.find(ownerKey) ?: return unavailable()
            return runRegistry.enter(owner) { sendAgentTaskGuidance(ownerKey, taskId, message) }
        }
        if (executionSession.ownerKey != ownerKey) return unavailable()
        val content = message.trim()
        if (content.isEmpty()) return unavailable()
        val state = _uiState.value
        val control = findTaskControl(taskId)?.takeIf { it.supportsGuidance } ?: return unavailable()
        val parentRun = control.parentRunId?.takeIf { it.isNotBlank() } ?: return unavailable()
        if (state.currentModel?.source == ModelInfo.ModelSource.WebHost && state.conversationId != null) {
            return executionScope.async {
                try {
                    remoteGuidanceMutex.withLock {
                        val cfg = checkNotNull(remoteObservationConfiguration)
                        val intent = buildJsonObject {
                            put("hostId", cfg.expectedHostId); put("conversationId", state.conversationId)
                            put("parentRunId", parentRun); put("taskId", taskId)
                            put("messageId", UUID.randomUUID().toString()); put("submittedAtMs", System.currentTimeMillis())
                            put("message", content)
                        }
                        val key = kotlinx.serialization.json.JsonArray(listOf(cfg.expectedHostId, state.conversationId, parentRun, taskId).map(::JsonPrimitive)).toString()
                        val preferences = context.getSharedPreferences("task-guidance-intents", android.content.Context.MODE_PRIVATE)
                        val status = com.nola.data.local.submitRecoverableTaskGuidance(intent,
                            read = { preferences.getString(key, null) },
                            write = { value -> check((if (value == null) preferences.edit().remove(key)
                                else preferences.edit().putString(key, value)).commit()) { "Cannot persist guidance intent" } },
                            transport = { frozen, receipt -> webAgentProvider.taskGuidanceCommand(frozen, receipt, cfg) })
                        check(status != "rejected") { "The original task instruction was rejected" }
                    }
                    observeRemoteAgentTasks(state.conversationId)
                    true
                } catch (error: Exception) {
                    if (error is kotlinx.coroutines.CancellationException) throw error
                    updateChat { it.copy(error = error.message ?: context.getString(R.string.chat_agent_error)) }
                    false
                }
            }
        }
        updateChat { it.copy(error = context.getString(R.string.chat_task_control_unavailable)) }
        return kotlinx.coroutines.CompletableDeferred(false)
    }

    private fun applyRemoteTaskProjection(event: SseEvent.TaskProjection) {
        val state = _uiState.value
        if (event.conversationId != state.conversationId || event.cursor < remoteTaskObservation.cursor()) return
        remoteTaskObservation.advance(event.cursor)
        if (event.planRows != null) {
            // Host list rows carry no parent-turn admission. Only the inspector consumes them.
            updateChat { it.copy(hostTaskList = event) }
            return
        }
        val projection = event.projection ?: return
        if (projection.revision >= state.coreTaskProjection.revision) {
            updateChat { it.copy(coreTaskProjection = projection, hostTaskList = null) }
        }
    }

    /** A reply can hand work to agents that go on after it. Does nothing while the list is already followed. */
    private fun followRemoteWork(conversationId: String) {
        if (_uiState.value.conversationId == conversationId && remoteObservationConfiguration != null) observeRemoteAgentTasks(conversationId)
    }

    private fun observeRemoteAgentTasks(conversationId: String) {
        val configuration = checkNotNull(remoteObservationConfiguration)
        remoteTaskObservation.observe(
            scope = executionScope,
            provider = webAgentProvider,
            configuration = configuration,
            conversationId = conversationId,
            target = { checkNotNull(progressTarget(conversationId)).let { it.remoteId to it.epoch } },
            isOwnerActive = { !executionSession.retired && _uiState.value.conversationId == conversationId },
            shouldReconnect = {
                val state = _uiState.value
                state.hostTaskList?.projection?.orderedTasks?.any { it.state.isActive } == true ||
                    state.coreTaskProjection.orderedTasks.any { it.state.isActive } ||
                    state.processingState !in setOf(ProcessingState.Idle, ProcessingState.Error)
            },
            onProjection = ::applyRemoteTaskProjection,
            onFailure = { updateChat { it.copy(error = context.getString(R.string.inspector_progress_unavailable)) } },
        )
    }

    fun dismissError(expected: ChatUiState): Boolean {
        val current = _uiState.value
        if (current !== expected) return false
        // Closing a banner is not cancellation, completion or release of the
        // active response. Only the runtime owns those fields.
        updateChat { if (it.error == expected.error) it.dismissingDisplayedError(it) else it }
        return true
    }

    private fun markConversationUnavailable() {
        _uiState.update {
            it.copy(
                processingState = ProcessingState.Error,
                currentResponse = "",
                replyProgress = null,
                activeResponseId = null,
                activeResponseStartedAt = null,
                thinking = "",
                thinkingFinished = true,
                hostPermissionQueue = emptyList(),
                error = context.getString(R.string.chat_conversation_unavailable)
            )
        }
    }

    internal val preparingExpertPicker = MutableStateFlow(false)
    private val conversationCreationMutex = kotlinx.coroutines.sync.Mutex()
    private val preparedDraftConversations = mutableMapOf<String, String>()
    /** The chat grew out of a new one on this phone. */
    internal fun startedHere(id: String) = preparedDraftConversations.containsValue(id)

    /** Source provenance comes from Core, never the current model or endpoint. */
    internal suspend fun prepareExpertPicker(): Boolean {
        if (preparingExpertPicker.value || composerDrafts.initializing.value || displayedState.value.processingState.blocksInput) return false
        preparingExpertPicker.value = true
        val state = displayedState.value
        val generation = conversationLoads.currentGeneration()
        fun current() = conversationLoads.currentGeneration() == generation && displayedState.value.conversationId == state.conversationId
        try {
            val id = state.conversationId

            val repository = expertSelectionRepository(id, true)
            val (directory, members) = withContext(Dispatchers.IO) {
                mainExpertDirectory(repository, inline = true) to id?.let { repository.forConversation(it)?.room?.room?.participants }.orEmpty()
            }
            if (!current()) return false
            captureExpertPickerSource(repository)
            pickerMembers.value = members.filter { it.active }.associateBy { it.agentId }
            conversationAgentDirectory.value = directory
            return true
        } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
        catch (error: Exception) {
            if (current()) composerDrafts.forConversation(state.conversationId).notice.value =
                error.localizedMessage ?: context.getString(R.string.expert_source_unavailable)
            return false
        } finally { preparingExpertPicker.value = false }
    }

    /** Resolve experts against their owning Host; names never choose a transport. */
    internal suspend fun expertRoomRepository(parentId: String? = displayedState.value.conversationId, expectedStoreEpoch: String? = null): com.nola.data.repository.AgentRoomRepository = withContext(Dispatchers.IO) {
        val conversation = parentId?.let { conversationRepo.getConversation(it) }
        val binding = conversation?.executionHostBinding ?: if (parentId == null) displayedState.value.executionHostBinding else null
        if (binding == null) return@withContext agentRooms
        val configuration = resolveBoundHost(binding)
        val source = parentId?.let { applicationRuntime.conversationSourceOwner(it) }
        if (source is com.nola.data.local.ConversationSourceOwner.Remote) require(source.hostId == configuration.expectedHostId)
        if (source == com.nola.data.local.ConversationSourceOwner.Local) {
            val local = applicationRuntime.loadConversationProjectionWindowV1(parentId, null, limit = 1, contentByteLimit = 4096)
            require(local.totalMessageCount == 0L) { "Local history cannot be used as a remote expert parent" }
        }
        check(source != com.nola.data.local.ConversationSourceOwner.Unavailable)
        var capturedEpoch = (source as? com.nola.data.local.ConversationSourceOwner.Remote)?.storeEpoch ?: expectedStoreEpoch
        require(expectedStoreEpoch == null || capturedEpoch == expectedStoreEpoch)
        lateinit var repository: com.nola.data.repository.AgentRoomRepository
        repository = com.nola.data.repository.AgentRoomRepository { envelope ->
            // Repository clients run inside their existing IO dispatcher. The
            // captured connection is revalidated before and after each request.
            kotlinx.coroutines.runBlocking {
                require(resolveBoundHost(binding) == configuration)
                if (parentId != null) require(applicationRuntime.conversationSourceOwner(parentId) == source)
                val response = webAgentProvider.expertRoomReply(envelope.getValue("command").jsonObject, configuration, capturedEpoch)
                val epoch = response.getValue("source_store_epoch").jsonPrimitive.content
                require(capturedEpoch == null || capturedEpoch == epoch); capturedEpoch = epoch
                require(resolveBoundHost(binding) == configuration)
                if (parentId != null) require(applicationRuntime.conversationSourceOwner(parentId) == source)
                repository.confirmRemoteSource(configuration.expectedHostId, epoch)
                response.getValue("result")
            }
        }
        repository.remoteHostId = configuration.expectedHostId
        repository
    }

    /** All history observations retain their persisted source instead of using today's selected model. */
    private suspend fun expertHistoryCommand(parentId: String, command: JsonObject, expectedSource: String? = null): JsonObject = withContext(Dispatchers.IO) {
        val source = applicationRuntime.conversationSourceOwner(parentId)
        require(expectedSource == null || source.toString() == expectedSource) { "Expert history source changed" }
        val result = when (source) {
            com.nola.data.local.ConversationSourceOwner.Local -> applicationRuntime.execute(buildJsonObject {
                put("type", "agent_room"); put("command", command)
            }).jsonObject
            is com.nola.data.local.ConversationSourceOwner.Remote -> {
                val parent = checkNotNull(conversationRepo.getConversation(parentId))
                val configuration = resolveBoundHost(checkNotNull(parent.executionHostBinding))
                require(configuration.expectedHostId == source.hostId)
                val response = webAgentProvider.readExpertHistoryCommand(command, configuration, source.storeEpoch)
                require(resolveBoundHost(checkNotNull(parent.executionHostBinding)) == configuration) { "Expert history connection changed" }
                response
            }
            else -> error(context.getString(R.string.expert_source_unavailable))
        }
        require(applicationRuntime.conversationSourceOwner(parentId) == source) { "Expert history source changed" }
        result
    }

    internal suspend fun loadExpertChildren(parentId: String, offset: Int): com.nola.data.repository.ExpertChildConversationPage {
        val source = withContext(Dispatchers.IO) { applicationRuntime.conversationSourceOwner(parentId) }
        return NolaJson.Default.decodeFromJsonElement<com.nola.data.repository.ExpertChildConversationPage>(expertHistoryCommand(parentId, buildJsonObject {
            put("type", "child_conversations"); put("conversation_id", parentId); put("offset", offset); put("limit", 40)
        }, source.toString())).validated(parentId, offset).copy(sourceIdentity = source.toString())
    }

    internal suspend fun namedExpertHistory(parentId: String, ref: InlineExpertMention): Pair<ExpertHistoryTarget, String>? {
        val pinned = ref.member ?: return null
        val first = loadExpertChildren(parentId, 0)
        val roomId = first.roomId ?: return null
        var page = first
        while (true) {
            if (page.roomId != roomId || page.roomRevision != first.roomRevision || page.sourceIdentity != first.sourceIdentity) return null
            val child = page.children.singleOrNull(ref::matchesHistory)
            if (child != null) {
                val description = if (!child.isCurrent) "" else try {
                    val repository = expertRoomRepository(parentId)
                    val room = withContext(Dispatchers.IO) { repository.forConversation(parentId)?.room }
                    room?.takeIf { it.room.id == roomId && it.revision == page.roomRevision }?.room?.participants
                        ?.singleOrNull { it.id == pinned.id && it.agentId == ref.agentId && it.agentRevision == ref.revision &&
                            it.contextConversationId == pinned.contextConversationId }?.description.orEmpty()
                } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                  catch (_: Exception) { "" }
                return ExpertHistoryTarget(parentId, roomId, page.sourceIdentity, child) to description
            }
            page = loadExpertChildren(parentId, page.nextOffset ?: return null)
        }
    }

    internal suspend fun loadExpertChildHistory(target: ExpertHistoryTarget, before: Long?): ReadOnlyHistoryWindow {
        val response = expertHistoryCommand(target.parentId, buildJsonObject {
            put("type", "child_history"); put("conversation_id", target.parentId); put("child_conversation_id", target.child.conversationId)
            put("before_ordinal", before?.let(::JsonPrimitive) ?: JsonNull); put("limit", 50); put("content_byte_limit", 262144)
        }, target.sourceIdentity)
        require(response["version"]?.jsonPrimitive?.content == "1" && response["conversation_id"]?.jsonPrimitive?.content == target.parentId &&
            response["child_conversation_id"]?.jsonPrimitive?.content == target.child.conversationId && response["room_id"]?.jsonPrimitive?.content == target.roomId)
        val returnedSource = com.nola.data.local.decodeConversationSourceOwner(response.getValue("source_owner").jsonObject)
        require(returnedSource == com.nola.data.local.ConversationSourceOwner.Local || returnedSource.toString() == target.sourceIdentity)
        val window = com.nola.domain.projection.ConversationProjectionV1Decoder.decodeWindow(response.getValue("window"))
        require(window.projection.conversationId == target.child.conversationId)
        return ReadOnlyHistoryWindow(window, com.nola.data.repository.expertChildExchangeSenders(response["expert_exchanges"], target.parentId, target.child))
    }

    internal suspend fun continueExpertChildHistory(parentId: String, child: com.nola.data.repository.ExpertChildConversation) {
        val repository = expertSelectionRepository(parentId)
        val association = withContext(Dispatchers.IO) { repository.forConversation(parentId) }
        val member = checkNotNull(association?.let { com.nola.data.repository.currentExpertChildMember(it.room, child) }) {
            context.getString(R.string.expert_profile_changed)
        }
        loadConversation(parentId)
        val generation = conversationLoads.currentGeneration()
        kotlinx.coroutines.withTimeout(10_000) { displayedState.first {
            it.conversationId == parentId && it.processingState != ProcessingState.BuildingContext
        } }
        check(conversationLoads.currentGeneration() == generation && displayedState.value.conversationId == parentId)
        captureExpertPickerSource(repository)
        val draft = composerDrafts.awaitReady(parentId)
        check(conversationLoads.currentGeneration() == generation && displayedState.value.conversationId == parentId)
        val text = draft.text.value
        val caret = androidx.compose.ui.text.TextRange((draft.caret ?: text.length).coerceIn(0, text.length))
        val inserted = insertExpert(androidx.compose.ui.text.input.TextFieldValue(text, caret), draft.mentions, caret,
            InlineExpertMention(0, "@${member.displayName}", member.agentId, member.agentRevision, member, expertPickerSource?.host, expertPickerSource?.epoch))
        draft.caret = inserted.value.selection.end
        draft.setContent(inserted.value.text, inserted.mentions)
    }

    internal suspend fun canReadExpertSource(id: String): Boolean = runCatching { expertRoomRepository(id); true }.getOrElse {
        if (it is kotlinx.coroutines.CancellationException) throw it
        false
    }

    private fun conversationAccessId(owner: String): String {
        val state = displayedState.value
        check(owner == composerDrafts.ownerKey(state.conversationId) && state.executionHostBinding == null &&
            state.currentModel?.source != ModelInfo.ModelSource.WebHost)
        return state.conversationId ?: UUID.fromString(owner.removePrefix("draft:")).toString()
    }

    internal suspend fun conversationAccess(owner: String, group: String? = null, allowed: Boolean = false): Set<String> {
        val id = conversationAccessId(owner)
        return withContext(Dispatchers.IO) { applicationRuntime.conversationAccess(id, group, allowed).blockedGroups }
    }

    internal suspend fun conversationAccessSources(owner: String, sourceId: String? = null, enabled: Boolean? = null,
        requestSourcePermission: (suspend () -> Boolean)? = null): List<ConversationAccessSource> = sourceSelectionMutex.withLock {
        val id = conversationAccessId(owner)
        val cloud = displayedState.value.currentModel?.source != ModelInfo.ModelSource.Local
        val healthId = ANDROID_HEALTH_DATA_SOURCE_ID
        val permissions = com.nola.core.AndroidConversationDataTools.permissions
        fun granted(permission: String) = androidx.core.content.ContextCompat.checkSelfPermission(context, permission) ==
            android.content.pm.PackageManager.PERMISSION_GRANTED
        if (enabled == true && sourceId != null && permissions[sourceId]?.let { !granted(it) } == true) {
            check(requestSourcePermission?.invoke() == true && granted(permissions.getValue(sourceId))) {
                context.getString(R.string.data_sources_status_access_needed)
            }
            check(conversationAccessId(owner) == id)
        }
        if (sourceId == healthId && enabled == true && !healthDataSource.hasAllReadPermissions()) {
            requestSourcePermission?.invoke()
            check(healthDataSource.hasReadPermission()) { context.getString(R.string.data_health_permission_needed) }
            check(conversationAccessId(owner) == id)
        }
        val (rows, revision) = withContext(Dispatchers.IO) {
            val health = readHealthConnectionState()
            val change = if (sourceId != null && (sourceId == healthId || permissions.containsKey(sourceId))) {
                sourceId to requireNotNull(enabled)
            } else null
            val system = applicationRuntime.systemSources(id, change)
            val overrides = com.nola.data.local.CanonicalDataSourceOverrides { applicationRuntime.execute(it.jsonObject) }
            if (sourceId != null && change == null) {
                require(sourceId.startsWith("data_source:"))
                val customId = sourceId.removePrefix("data_source:")
                require(overrides.resolve(id, System.currentTimeMillis(), cloud).any { it.sourceId == customId && it.canSelect })
                overrides.set(id, customId, when (enabled) {
                    true -> com.nola.data.local.CanonicalDataSourceOverride.Enabled
                    false -> com.nola.data.local.CanonicalDataSourceOverride.Disabled
                    null -> com.nola.data.local.CanonicalDataSourceOverride.Inherit
                }, System.currentTimeMillis())
            }
            val selections = overrides.resolve(id, System.currentTimeMillis(), cloud).associateBy { it.sourceId }
            val custom = memoryProfileDataStore.dataSources(emptySet()).map { source ->
                val row = selections[source.id]
                ConversationAccessSource("data_source:${source.id}", source.name, row?.enabled == true, row?.canSelect == true, row?.policyReason)
            }
            val selected = healthId in system.allowed
            val deviceAvailable = health == UnifiedDataSourceConnectionState.Ready || health == UnifiedDataSourceConnectionState.NeedsPermission
            val healthRow = ConversationAccessSource(healthId, "Health Connect", selected,
                selected || (deviceAvailable && healthId in system.selectable),
                when {
                    !deviceAvailable -> "device_unavailable"
                    health == UnifiedDataSourceConnectionState.NeedsPermission -> "authorization_unavailable"
                    else -> null
                })
            val deviceRows = permissions.map { (key, permission) ->
                val label = when (key) {
                    com.nola.core.AndroidConversationDataTools.CONTACTS -> R.string.notifications_source_contact
                    com.nola.core.AndroidConversationDataTools.CALENDARS -> R.string.chat_calendar_events
                    else -> R.string.chat_calendar_reminders
                }
                ConversationAccessSource(key, context.getString(label), key in system.allowed,
                    key in system.selectable || key in system.allowed, when {
                        key !in system.selectable -> "conversation_access_denied"
                        !granted(permission) -> "authorization_unavailable"
                        else -> null
                    })
            }
            (custom + healthRow + deviceRows) to system.configurationRevision.takeIf { change != null }
        }
        fun applySelection(state: ChatUiState): ChatUiState {
            if (composerDrafts.ownerKey(state.conversationId) != owner) return state
            return state.copy(configurationRevision = maxOf(state.configurationRevision, revision ?: 0L),
                selectedDataSourceIds = rows.filter { it.selected }.map { it.id },
                selectableSourceIds = rows.filter { it.available }.mapTo(mutableSetOf()) { it.id })
        }
        // A late presentation update from the previous turn must retain the new Core revision.
        runRegistry.find(owner)?.state?.update(::applySelection)
        displayedState.update(::applySelection)
        rows
    }

    private fun draftConversationId(draftOwner: String): String =
        preparedDraftConversations[draftOwner] ?: UUID.fromString(draftOwner.removePrefix("draft:")).toString()

    private suspend fun ensureConversation(state: ChatUiState, draftOwner: String): String = conversationCreationMutex.withLock {
        state.conversationId?.let { return@withLock it }
        // Use the mode the composer showed when this was sent. With nothing chosen,
        // here or in Settings, leave it absent so the Core that runs the chat decides.
        val default = withContext(Dispatchers.IO) { applicationRuntime.defaultPermissionMode() }
        val selected = composerDrafts.pendingConfiguration()?.takeIf { composerDrafts.ownerKey(null) == draftOwner }?.permissionMode
            ?: state.permissionMode.takeIf { it != (default ?: AndroidAgentPermissionMode.WorkspaceAuto) } ?: default
        val id = draftConversationId(draftOwner)
        val prepared = conversationRepo.getConversation(id)
        val conv = when {
            prepared == null -> conversationRepo.createConversation(
                id = id,
                modelInfo = state.currentModel,
                promptResponseStyle = state.responseStyleOverride,
                permissionMode = selected?.wireValue,
                parameters = state.effectiveGenerationParameters,
                hostBinding = state.executionHostBinding,
            )
            selected != null && prepared.permissionMode != selected.wireValue -> {
                // A previous attempt created the header but stopped before admission.
                conversationRepo.updatePermissionMode(id, selected.wireValue, prepared.configurationRevision, PermissionConfigurationOwner.Inactive)
                conversationRepo.getConversation(id) ?: error(context.getString(R.string.chat_conversation_unavailable))
            }
            else -> prepared
        }
        if (selected != null && conv.permissionMode != selected.wireValue) {
            throw UnconfirmedPermission(selected, context.getString(R.string.chat_permission_state_failed))
        }
        preparedDraftConversations[draftOwner] = conv.id
        composerDrafts.bindConversation(conv.id, draftOwner)
        loadConversations()
        conv.id
    }

    private suspend fun updateFirstMessageTitle(owner: String, firstMessageId: String? = null, text: String = "", admittedByHost: Boolean = false) {
        try {
            val changed = withContext(Dispatchers.IO) {
                if (firstMessageId == null) applicationRuntime.refreshFirstMessageTitle(owner)
                else applicationRuntime.updateFirstMessageTitle(owner, firstMessageId, text.replace(CHAT_ATTACHMENT_BLOCK, "").trim().take(80),
                    verifiedHostHistory = admittedByHost)
            }
            if (changed) loadConversations()
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            Log.w("NolaAgentProtocol", "Unable to update first-message title", failure)
        }
    }

    private suspend fun finalizeResponse(convId: String, currentOwner: () -> Boolean = { _uiState.value.conversationId == convId }) {
        if (!currentOwner()) return
        Log.d("NolaAgentProtocol", "ui_finalize_begin")
        val toolEvents = _uiState.value.toolEvents
        val responseId = checkNotNull(_uiState.value.activeResponseId) { "Canonical assistant completion has no active message identity" }
        val canonicalMessages = withContext(Dispatchers.IO) {
            val tail = applicationRuntime.loadConversationProjectionWindowV1(convId, limit = 2)
            if (tail.projection.messages.any { it.messageId == responseId }) CanonicalConversationProjector.project(assistantJournal.overlay(tail.projection, tail.assistantJournalHeads))
            else conversationRepo.getMessages(convId)
        }
        if (!currentOwner() || _uiState.value.activeResponseId != responseId) return
        val assistantMsg = checkNotNull(canonicalMessages.lastOrNull { it.id == responseId && it.role == ChatRole.assistant }) {
            "Canonical conversation projection is missing assistant message $responseId"
        }
        val response = assistantMsg.text
        // A stop or tool-only turn often has no prose. Apply the final Core parts
        // before removing the live bubble so completed calls and cancellations survive.
        val hasActivity = assistantMsg.canonicalParts.any { it is ConversationProjectionV1.Part.Tool ||
            it is ConversationProjectionV1.Part.Reasoning && !it.summary.isNullOrBlank() }
        if (response.isNotEmpty() || hasActivity) {
            _uiState.update { it.copy(messages = CanonicalConversationProjector.mergeJournalMessage(it.messages, canonicalMessages, assistantMsg)).completeAssistantTurn(assistantMsg) }
            Log.d("NolaAgentProtocol", "ui_finalize_idle characters=${response.length}")
            executionScope.launch {
                delay(2_500)
                _uiState.update { s -> if (s.revealResponseId == assistantMsg.id) s.copy(revealResponseId = null) else s }
            }
            if (response.isNotBlank() && !executionSession.successorCancellationRequested) {
                recordPersonalIntelligenceTurn(convId, response, toolEvents.isNotEmpty())
            }
        } else _uiState.update { it.resetTurnToIdle(clearAnswerSources = true) }
        if (currentOwner()) runCatching { refreshPermissionOwnerProjection() }
        updateFirstMessageTitle(convId); checkAutoCompact(convId); traceCoordinator.reset()
    }

    private fun recordPersonalIntelligenceTurn(conversationId: String, response: String, usedTools: Boolean) {
        val model = _uiState.value.currentModel; val eventId = UUID.randomUUID().toString(); val route = model?.source?.name?.lowercase() ?: "unknown"
        executionScope.launch(Dispatchers.IO) {
            runCatching {
                PersonalIntelligenceCore(applicationRuntime).ingest(IntelligenceIngestRequest(
                    events = listOf(IntelligenceEvent(id = eventId, source = "conversation", kind = "turn.completed", subject = conversationId,
                        summary = response.trim().take(280), importance = if (usedTools) 0.55 else 0.35, confidence = 1.0,
                        tags = listOf("conversation", route), dedupe_key = "conversation:$conversationId:$eventId")),
                    outcomes = listOf(IntelligenceTaskOutcome(task_type = if (usedTools) "agent_conversation" else "conversation",
                        route = route, model = model?.name.orEmpty(), success = response.isNotBlank())),
                ))
            }
        }
    }

    private fun withPermissionOwner(requestId: String, block: () -> Unit) {
        if (runRegistry.current == null) {
            runRegistry.permissionOwner(requestId)?.let { runRegistry.enter(it, block) }
            return
        }
        block()
    }

    private fun localPermissionDecision(requestId: String, allow: Boolean): AndroidAgentPermissionDecision =
        AndroidAgentPermissionDecision(
            requestId = requestId,
            decision = if (allow) com.nola.core.AndroidAgentPermissionUserDecision.AllowOnce else com.nola.core.AndroidAgentPermissionUserDecision.Deny,
        ).withConversationScope(allow && permissionSession.shouldRememberLocalGrant())

    fun resolveLocalAgentPermission(
        requestId: String,
        userApproved: Boolean,
        rememberForConversation: Boolean = false,
    ) = withPermissionOwner(requestId) {
        val request = _uiState.value.agentPermissionRequest ?: return@withPermissionOwner
        if (request.requestId != requestId) return@withPermissionOwner
        if (request.originKind == "user_question") {
            completeLocalAgentPermission(AndroidAgentPermissionDecision(requestId, com.nola.core.AndroidAgentPermissionUserDecision.Deny))
            return@withPermissionOwner
        }
        permissionSession.rememberLocalGrant(userApproved && rememberForConversation)
        when (val action = agentPermissionBroker.actionFor(request, userApproved)) {
            is AndroidAgentPermissionAction.Immediate -> completeLocalAgentPermission(localPermissionDecision(action.requestId, action.allow))
            is AndroidAgentPermissionAction.Unavailable -> {
                _uiState.update { it.copy(error = action.reason) }
                completeLocalAgentPermission(AndroidAgentPermissionDecision(action.requestId, com.nola.core.AndroidAgentPermissionUserDecision.Deny))
            }
            else -> _uiState.update { it.copy(agentPermissionAction = action) }
        }
    }

    fun completeLocalRuntimePermission(requestId: String, grants: Map<String, Boolean>) = withPermissionOwner(requestId) {
        val decision = agentPermissionBroker.runtimeResult(requestId, grants)
        completeLocalAgentPermission(decision.withConversationScope(decision.isAllowed && permissionSession.shouldRememberLocalGrant()))
    }

    fun completeLocalScopedResource(requestId: String, uri: Uri?, write: Boolean, persistable: Boolean = false) = withPermissionOwner(requestId) {
        val decision = agentPermissionBroker.scopedResourceResult(
            requestId = requestId, uri = uri, write = write,
            persistable = persistable || permissionSession.shouldRememberLocalGrant(),
        )
        completeLocalAgentPermission(decision.withConversationScope(decision.isAllowed && permissionSession.shouldRememberLocalGrant()))
    }

    fun completeLocalHealthPermission(requestId: String, granted: Boolean) = withPermissionOwner(requestId) {
        completeLocalAgentPermission(localPermissionDecision(requestId, granted))
    }

    private fun completeLocalAgentPermission(decision: AndroidAgentPermissionDecision) {
        launchedAgentPermissionTracker.clearIf(decision.requestId)
        if (permissionSession.hasDeviceToolRequest(decision.requestId)) { completeBridgeDevicePermission(decision); return }
        _uiState.update { it.copy(agentPermissionAction = null) }
        permissionSession.clearLocalGrantPreference()
        executionScope.launch {
            val turnHandle = turnRuntime.agentTurnHandle() ?: run {
                _uiState.update { it.copy(agentPermissionRequest = null, agentPermissionAction = null, error = context.getString(R.string.chat_agent_error)) }; return@launch
            }
            runCancellable { turnHandle.resolvePermission(decision) }
                .onSuccess {
                    permissionSession.finishInstruction(decision.requestId)
                    _uiState.update { if (permissionResponseStillCurrent(decision.requestId, it.agentPermissionRequest?.requestId)) it.copy(agentPermissionRequest = null, agentPermissionAction = null) else it }
                }
                .onFailure { error ->
                    permissionSession.finishInstruction(decision.requestId)
                    _uiState.update { if (permissionResponseStillCurrent(decision.requestId, it.agentPermissionRequest?.requestId)) it.copy(agentPermissionAction = null, error = error.message) else it }
                }
        }
    }

    private fun completeBridgeDevicePermission(decision: AndroidAgentPermissionDecision) {
        launchedAgentPermissionTracker.clearIf(decision.requestId)
        val request = permissionSession.takeDeviceToolRequest(decision.requestId) ?: return
        val configuration = remoteObservationConfiguration?.copy(); val stateSnapshot = _uiState.value
        _uiState.update { it.copy(agentPermissionRequest = null, agentPermissionAction = null, hostPermissionQueue = permissionSession.hostRequests()) }
        executionScope.launch {
            val result = executeBridgeDeviceCall(request, decision, { hostCall ->
                val bridgePlan = localToolPlan(stateSnapshot.conversationId ?: request.sessionId, stateSnapshot)
                withContext(Dispatchers.IO) { agentHostExecutor.execute(hostCall, bridgePlan) }
            }, context)
            val payload = mapOf(
                "protocol_version" to request.protocolVersion, "nonce" to request.nonce, "request_id" to request.id,
                "host_id" to request.hostId, "client_id" to request.clientId, "session_id" to request.sessionId,
                "tool_name" to request.toolName, "output" to result.output, "error" to result.isError,
            )
            runCancellable {
                webAgentProvider.submitDeviceToolResult(payload, configuration)
                traceCoordinator.permissionResolved(request.id, request.toolName, decision.isAllowed)?.let { applyTraceEvent(it) }
            }.onFailure { error ->
                _uiState.update {
                    if (it.conversationId != request.sessionId && it.v2SessionId != request.sessionId) it
                    else it.copy(processingState = ProcessingState.BuildingContext, error = error.message ?: context.getString(R.string.chat_agent_error))
                }
            }
        }
    }

    private fun ensureTraceSession(convId: String): AgentTraceSession {
        val binding = traceCoordinator.ensure(convId, _uiState.value.activeTurnId, _uiState.value.activeResponseId)
        if (_uiState.value.activeTurnId != binding.turnId) _uiState.update { it.copy(activeTurnId = binding.turnId) }
        return binding.session
    }

    private suspend fun applyTraceEvent(event: AgentTraceEvent) {
        val projection = traceCoordinator.accept(event, _uiState.value.activeTurnId, _uiState.value.activeResponseId) ?: return
        _uiState.update { it.applyTraceProjection(projection) }
    }

    private suspend fun checkAutoCompact(convId: String, mode: String = "normal") {
        val conv = conversationRepo.getConversation(convId) ?: return
        val messages = conversationRepo.getActiveMessages(convId)
        val state = _uiState.value
        val route = when (state.currentModel?.source) { ModelInfo.ModelSource.Local -> AndroidContextRoute.Local; ModelInfo.ModelSource.WebHost -> AndroidContextRoute.Web; else -> AndroidContextRoute.Cloud }
        val tools = when (route) {
            AndroidContextRoute.Local -> localToolPlan(convId, state).tools
            AndroidContextRoute.Web -> webAgentProvider.contextToolSchemas(convId, state.hybridDeviceToolsEnabled, state.hybridDeviceCapabilities, state.permissionMode)
            else -> emptyList()
        }
        prepareFinalContext(conv, messages, messages.lastOrNull { it.role == ChatRole.user }?.text.orEmpty(), route, tools, mode)
        val (refreshedConv, refreshedMessages) = withContext(Dispatchers.IO) { conversationRepo.getConversation(convId) to conversationRepo.getActiveMessages(convId) }
        if (mode == "force_summary" || refreshedConv?.sessionMemory != conv.sessionMemory || refreshedMessages.size != messages.size) {
            updateConversationState(convId) { it.copy(sessionMemory = refreshedConv?.sessionMemory ?: it.sessionMemory, messages = refreshedMessages) }
        }
    }

    private suspend fun prepareFinalContext(
        conv: Conversation, messages: List<ConversationMessage>, currentUserText: String,
        route: AndroidContextRoute, tools: List<JsonElement> = emptyList(), mode: String = "normal", turnState: ChatUiState = _uiState.value,
    ): AndroidPreparedContext {
        val useWebHost = route == AndroidContextRoute.Web
        val result = contextPreparer.prepare(ChatContextPreparationRequest(
            conversation = conv, messages = messages, currentUserText = currentUserText, route = route, tools = tools, mode = mode,
            responseStyle = turnState.responseStyle, parameters = turnState.effectiveGenerationParameters,
            access = withContext(Dispatchers.IO) { applicationRuntime.conversationAccess(conv.id) },
            uploadedSkills = if (useWebHost) turnState.hostUploadedSkills else turnState.uploadedSkills,
            uploadedDocuments = if (useWebHost) turnState.hostUploadedDocuments else turnState.uploadedDocuments,
        ))
        _uiState.update { cur ->
            val prev = cur.contextUsageDetail
            cur.copy(
                contextUsage = (result.usage.usagePercent / 100f).coerceIn(0f, 1f),
                contextTokens = result.usage.totalTokens, contextMaxTokens = result.usage.maxTokens,
                contextUsageDetail = result.usage.copy(
                    cachedInputTokens = result.usage.cachedInputTokens ?: prev?.cachedInputTokens,
                    cacheWriteInputTokens = result.usage.cacheWriteInputTokens ?: prev?.cacheWriteInputTokens,
                    promptCacheStatus = result.usage.promptCacheStatus ?: prev?.promptCacheStatus,
                    cacheHitRateBps = result.usage.cacheHitRateBps ?: prev?.cacheHitRateBps,
                    cacheReportedRequests = result.usage.cacheReportedRequests ?: prev?.cacheReportedRequests,
                    cacheUnreportedRequests = result.usage.cacheUnreportedRequests ?: prev?.cacheUnreportedRequests,
                ),
            )
        }
        return result.prepared
    }

    private suspend fun recordPreparedDataSourceUsage(prepared: AndroidPreparedContext, conversationId: String, route: AndroidContextRoute) =
        contextPreparer.recordDataSourceUsage(prepared, conversationId, route)

    private suspend fun localToolPlan(convId: String, state: ChatUiState): AgentCoreAndroidToolPlan =
        withContext(Dispatchers.IO) { agentTurnService.toolPlan(convId, state.agentMode, state.permissionMode) }

    private fun String.toModelSource(): ModelInfo.ModelSource? = when (this) {
        "local" -> ModelInfo.ModelSource.Local; "cloud" -> ModelInfo.ModelSource.Cloud; "web-host" -> ModelInfo.ModelSource.WebHost; else -> null
    }

    override fun onCleared() { continuity.leave(); continuity.clearQuestion(); composerDrafts.close(); runRegistry.clear(); super.onCleared() }
}

internal object ConversationLoadCommitGate {
    fun shouldCommit(requestedGeneration: Long, currentGeneration: Long): Boolean = requestedGeneration == currentGeneration
}

internal suspend fun executeBridgeDeviceCall(
    request: SseEvent.DeviceToolRequest, decision: AndroidAgentPermissionDecision,
    executor: suspend (com.nola.core.AndroidAgentHostCallRequest) -> com.nola.core.AndroidAgentHostCallResult, context: Context? = null,
): com.nola.core.AndroidAgentHostCallResult {
    fun errorResult(vararg pairs: Pair<String, String>) = com.nola.core.AndroidAgentHostCallResult(request.id, JsonObject(pairs.associate { (k, v) -> k to JsonPrimitive(v) }), isError = true)
    if (!decision.isAllowed) return errorResult("error" to (context?.getString(R.string.chat_error_permission_denied) ?: "Permission denied by user or system"))
    val hostCall = com.nola.core.AndroidAgentHostCallRequest(request.id, request.toolName, request.capability, request.arguments, decision.scopedUri?.let { uri -> buildJsonObject { put("uri", uri) } })
    return try { executor(hostCall) } catch (c: CancellationException) { throw c } catch (e: Exception) {
        errorResult("error" to (e.message ?: context?.getString(R.string.chat_error_device_tool_failed) ?: "Device tool execution failed"), "capability" to request.capability, "tool_name" to request.toolName)
    }
}

internal class LaunchedAgentPermissionTracker {
    private var active: AndroidAgentPermissionAction? = null
    fun current(): AndroidAgentPermissionAction? = active
    fun beginLaunch(action: AndroidAgentPermissionAction): Boolean { if (active?.requestId == action.requestId) return false; active = action; return true }
    fun <T : AndroidAgentPermissionAction> consume(clazz: Class<T>): T? = active?.takeIf(clazz::isInstance)?.let { active = null; clazz.cast(it) }
    fun clearIf(requestId: String) { if (active?.requestId == requestId) active = null }
    fun clear() { active = null }
}

internal fun projectV2ExpertReply(
    existing: Map<ChatViewModel.ExpertParentMessageKey, List<ChatViewModel.ConversationExpertReply>>,
    conversationId: String, parentUserMessageId: String, turnId: String?, event: SseEvent.V2ExpertReply,
): Map<ChatViewModel.ExpertParentMessageKey, List<ChatViewModel.ConversationExpertReply>> {
    val content = event.content
    val expertName = event.expertName.ifBlank { event.expertId.ifBlank { "Expert" } }
    val expertId = event.expertId.ifBlank { expertName }
    val roomId = event.roomId.ifBlank { conversationId }
    val submissionId = "v2-expert:${turnId?.takeIf(String::isNotBlank) ?: parentUserMessageId}:$expertId"
    val participant = com.nola.data.repository.RoomParticipant(expertId, expertId, 1L, expertName, "v2-room:$roomId:$expertId", true, event.role)
    val reply = ChatViewModel.ConversationExpertReply(participant, submissionId, "completed", content, thinkingFinished = true, isStreaming = false)
    val parentKey = ChatViewModel.ExpertParentMessageKey(conversationId, parentUserMessageId)
    val currentRows = existing[parentKey].orEmpty()
    val idx = currentRows.indexOfFirst { it.submissionId == submissionId }
    val updatedRows = if (idx >= 0) currentRows.toMutableList().also { list ->
        val prev = list[idx].text
        val merged = when { content.isEmpty() -> prev; prev.isEmpty() -> content; content.startsWith(prev) -> content; else -> prev + content }
        list[idx] = reply.copy(text = merged)
    } else currentRows + reply
    return existing + (parentKey to updatedRows)
}

internal fun encodeV2AssistantMessageMeta(state: ChatUiState): Map<String, String>? {
    val meta = buildMap {
        putAll(encodeAgentTraceProjectionForMeta(state.thinking, state.traceProjection.phase))
        encodeHostToolEventsForMeta(state.toolEvents)?.let(::putAll)
        putAll(contextUsageMessageMeta(state))
    }
    return meta.takeIf { it.isNotEmpty() }
}

internal fun completeV2TurnState(
    state: ChatUiState, convId: String, resolvedSessionId: String?, eventFinalText: String, fallbackResponseId: String, fallbackStartedAt: Long,
): ChatUiState {
    val finalText = eventFinalText.takeIf(String::isNotBlank) ?: state.currentResponse
    val messageMeta = encodeV2AssistantMessageMeta(state)
    val completed = if (finalText.isNotEmpty() || messageMeta != null) {
        state.completeAssistantTurn(ConversationMessage(
            id = state.activeResponseId ?: fallbackResponseId, conversationId = convId, role = ChatRole.assistant,
            text = finalText, createdAt = state.activeResponseStartedAt ?: fallbackStartedAt, meta = messageMeta,
            replyProgress = state.replyProgress,
        ))
    } else {
        state.copy(processingState = ProcessingState.Idle, currentResponse = "", replyProgress = null, activeResponseId = null, activeTurnId = null,
            activeResponseStartedAt = null, thinking = "", thinkingFinished = true, toolEvents = emptyList(), hostPermissionQueue = emptyList())
    }
    return completed.copy(v2SessionId = resolvedSessionId ?: completed.v2SessionId, userQuestionQueue = emptyList(), submittingUserQuestionId = null)
}

// Legacy Host events lack a final per-call journal. Preserve all terminal facts,
// including genuine failures that preceded a later stop or disconnect.
private fun finalizeRunningToolEvents(events: List<HostAgentToolEvent>, terminalStatus: String): List<HostAgentToolEvent> =
    events.map { event ->
        if (event.hasUnfinishedStatus()) event.copy(status = terminalStatus, error = false) else event
    }

internal class V2StreamDeltaCoalescer(
    // 8ms (120Hz) micro-coalescing feeds SmoothStreamingMarkdownRenderer's
    // Choreographer adaptive pacer with near-zero latency while collapsing bursts.
    private val cadenceMs: Long = 8L,
    private val clockMs: () -> Long = { System.nanoTime() / 1_000_000L },
) {
    private val lock = Any()
    private val textBuffer = StringBuilder()
    private val reasoningBuffer = StringBuilder()
    private val unsyncedText = StringBuilder()
    private val unsyncedReasoning = StringBuilder()
    // Preserve the order of Core deltas while the two text buffers are batched.
    // String.length uses UTF-16, matching the snapshot and completed receipt.
    private var bufferedProgress: ReplyProgress? = null
    private var committedReasoningLength = 0
    private var lastFlushAtMs: Long = Long.MIN_VALUE
    private var flushJob: Job? = null
    private var firstTextPending: Boolean = true
    private var firstReasoningPending: Boolean = true
    private var generation: Long = 0L

    fun hasPresentedDeltas(owner: ChatUiState, frame: StreamingTurnState): Boolean = synchronized(lock) {
        frame.isStreaming && owner.activeResponseId != null && frame.assistantMessageId == owner.activeResponseId &&
            frame.conversationId == owner.conversationId &&
            (unsyncedText.isNotEmpty() || unsyncedReasoning.isNotEmpty()) &&
            frame.currentResponse.length == owner.currentResponse.length + unsyncedText.length &&
            frame.thinking.length == owner.thinking.length + unsyncedReasoning.length &&
            frame.currentResponse.startsWith(owner.currentResponse) &&
            frame.thinking.startsWith(owner.thinking) &&
            (unsyncedText.isEmpty() || frame.currentResponse.endsWith(unsyncedText)) &&
            (unsyncedReasoning.isEmpty() || frame.thinking.endsWith(unsyncedReasoning))
    }

    fun appendText(
        delta: String,
        scope: kotlinx.coroutines.CoroutineScope,
        stateFlow: MutableStateFlow<ChatUiState>,
        streamingFlow: MutableStateFlow<StreamingTurnState>? = null,
        isDisplayed: () -> Boolean = { true },
    ) = append(delta, isReasoning = false, scope, stateFlow, streamingFlow, isDisplayed)

    fun appendReasoning(
        delta: String,
        scope: kotlinx.coroutines.CoroutineScope,
        stateFlow: MutableStateFlow<ChatUiState>,
        streamingFlow: MutableStateFlow<StreamingTurnState>? = null,
        isDisplayed: () -> Boolean = { true },
    ) = append(delta, isReasoning = true, scope, stateFlow, streamingFlow, isDisplayed)

    private fun append(
        delta: String,
        isReasoning: Boolean,
        scope: kotlinx.coroutines.CoroutineScope,
        stateFlow: MutableStateFlow<ChatUiState>,
        streamingFlow: MutableStateFlow<StreamingTurnState>?,
        isDisplayed: () -> Boolean,
    ) {
        if (delta.isEmpty()) return
        val shouldFlushNow: Boolean
        synchronized(lock) {
            val owner = stateFlow.value
            val previous = bufferedProgress ?: owner.replyProgress ?: ReplyProgress(null, 0)
            val active = when {
                delta.isBlank() -> previous.activeReasoningStartUtf16
                isReasoning -> previous.activeReasoningStartUtf16
                    ?: (owner.thinking.length + unsyncedReasoning.length + reasoningBuffer.length)
                else -> null
            }
            bufferedProgress = previous.copy(activeReasoningStartUtf16 = active)
            (if (isReasoning) reasoningBuffer else textBuffer).append(delta)
            val now = clockMs()
            val elapsed = if (lastFlushAtMs == Long.MIN_VALUE) cadenceMs else now - lastFlushAtMs
            val firstPending = if (isReasoning) firstReasoningPending else firstTextPending
            shouldFlushNow = firstPending || elapsed >= cadenceMs
            if (shouldFlushNow) {
                if (isReasoning) firstReasoningPending = false else firstTextPending = false
            } else if (flushJob?.isActive != true) {
                val scheduledGen = generation
                val remainingDelayMs = (cadenceMs - elapsed).coerceAtLeast(1L)
                flushJob = scope.launch {
                    delay(remainingDelayMs)
                    if (streamingFlow != null) flushStreaming(scope, stateFlow, streamingFlow, isDisplayed, expectedGeneration = scheduledGen)
                    else flush(stateFlow, expectedGeneration = scheduledGen)
                }
            }
        }
        if (shouldFlushNow) {
            if (streamingFlow != null) flushStreaming(scope, stateFlow, streamingFlow, isDisplayed)
            else flush(stateFlow)
        }
    }

    private fun flushStreaming(
        scope: kotlinx.coroutines.CoroutineScope,
        stateFlow: MutableStateFlow<ChatUiState>,
        streamingFlow: MutableStateFlow<StreamingTurnState>,
        isDisplayed: () -> Boolean,
        expectedGeneration: Long? = null,
    ) {
        val textDelta: String
        val reasoningDelta: String
        val capturedGen: Long
        val progress: ReplyProgress?
        var hasMoreBuffered = false
        synchronized(lock) {
            if (expectedGeneration != null && expectedGeneration != generation) return
            flushJob?.cancel(); flushJob = null
            if (textBuffer.isEmpty() && reasoningBuffer.isEmpty()) return
            capturedGen = generation
            progress = bufferedProgress
            textDelta = textBuffer.toString()
            textBuffer.setLength(0)
            reasoningDelta = reasoningBuffer.toString()
            reasoningBuffer.setLength(0)
            unsyncedText.append(textDelta); unsyncedReasoning.append(reasoningDelta)
            lastFlushAtMs = clockMs()
            if (textDelta.isNotEmpty()) firstTextPending = false
            if (reasoningDelta.isNotEmpty()) firstReasoningPending = false
            hasMoreBuffered = false
        }
        if (stateFlow.value.processingState != ProcessingState.Streaming) {
            stateFlow.update { state ->
                if (synchronized(lock) { generation } != capturedGen) state
                else state.copy(processingState = ProcessingState.Streaming)
            }
        }
        if (!isDisplayed()) return
        streamingFlow.update { s ->
            if (synchronized(lock) { generation } != capturedGen) return@update s
            s.copy(
                currentResponse = if (textDelta.isEmpty()) s.currentResponse else s.currentResponse + textDelta,
                thinking = if (reasoningDelta.isEmpty()) s.thinking else s.thinking + reasoningDelta,
                thinkingFinished = progress?.activeReasoningStartUtf16 == null,
                replyProgress = progress,
                isStreaming = true,
            )
        }
    }

    fun flush(
        stateFlow: MutableStateFlow<ChatUiState>,
        expectedGeneration: Long? = null,
    ) {
        val textDelta: String
        val reasoningDelta: String
        val capturedGen: Long
        val progress: ReplyProgress?
        synchronized(lock) {
            if (expectedGeneration != null && expectedGeneration != generation) return
            flushJob?.cancel(); flushJob = null
            if (unsyncedText.isEmpty() && unsyncedReasoning.isEmpty() && textBuffer.isEmpty() && reasoningBuffer.isEmpty()) return
            capturedGen = generation
            progress = bufferedProgress
            bufferedProgress = null
            unsyncedText.append(textBuffer); unsyncedReasoning.append(reasoningBuffer)
            textDelta = unsyncedText.toString(); reasoningDelta = unsyncedReasoning.toString()
            textBuffer.setLength(0); reasoningBuffer.setLength(0)
            unsyncedText.setLength(0); unsyncedReasoning.setLength(0)
            lastFlushAtMs = clockMs()
            if (textDelta.isNotEmpty()) firstTextPending = false
            if (reasoningDelta.isNotEmpty()) firstReasoningPending = false
        }
        stateFlow.update { state ->
            if (synchronized(lock) { generation } != capturedGen) return@update state
            state.copy(
                currentResponse = if (textDelta.isEmpty()) state.currentResponse else state.currentResponse + textDelta,
                thinking = if (reasoningDelta.isEmpty()) state.thinking else state.thinking + reasoningDelta,
                processingState = ProcessingState.Streaming,
                thinkingFinished = progress?.activeReasoningStartUtf16 == null,
                replyProgress = progress,
            )
        }
    }

    fun checkpoint(reasoningLength: Int) {
        synchronized(lock) { committedReasoningLength = reasoningLength }
    }

    fun resetForRetry(): Int = synchronized(lock) {
        reset(keepCheckpoint = true)
        committedReasoningLength
    }

    fun reset(keepCheckpoint: Boolean = false) {
        synchronized(lock) {
            generation += 1L
            if (!keepCheckpoint) committedReasoningLength = 0
            bufferedProgress = null
            flushJob?.cancel(); flushJob = null
            textBuffer.setLength(0); reasoningBuffer.setLength(0)
            unsyncedText.setLength(0); unsyncedReasoning.setLength(0)
            lastFlushAtMs = Long.MIN_VALUE
            firstTextPending = true; firstReasoningPending = true
        }
    }
}

internal fun enqueueV2UserQuestion(state: ChatUiState, prompt: V2UserQuestionPrompt): ChatUiState {
    val current = state.userQuestionQueue
    val idx = current.indexOfFirst { it.requestId == prompt.requestId }
    val updated = if (idx >= 0) current.toMutableList().apply { this[idx] = prompt } else current + prompt
    return state.copy(userQuestionQueue = updated, processingState = ProcessingState.Streaming, thinkingFinished = true)
}

internal suspend fun submitV2UserQuestionResponse(
    requestId: String,
    answer: String?,
    stateFlow: MutableStateFlow<ChatUiState>,
    hasConfiguration: Boolean,
    missingConfigMessage: String,
    fallbackErrorMessage: String,
    submitRemote: suspend (conversationId: String, requestId: String, answer: String?) -> Unit,
) {
    val snapshot = stateFlow.value
    val prompt = snapshot.userQuestionQueue.firstOrNull()?.takeIf { it.requestId == requestId } ?: return
    val targetConversationId = snapshot.v2SessionId?.takeIf { it.isNotBlank() }
        ?: prompt.conversationId.takeIf { it.isNotBlank() }
        ?: snapshot.conversationId?.takeIf { it.isNotBlank() }
    fun ownsPrompt(state: ChatUiState) = state.conversationId == snapshot.conversationId &&
        state.v2SessionId == snapshot.v2SessionId && state.userQuestionQueue.firstOrNull()?.requestId == requestId

    // A second tap can arrive before Compose disables the choices. Claim only
    // the current head, atomically with any incoming stream projection.
    stateFlow.update { current ->
        if (!ownsPrompt(current) || current.submittingUserQuestionId != null) return
        if (!hasConfiguration || targetConversationId == null) current.copy(error = missingConfigMessage)
        else current.copy(submittingUserQuestionId = requestId, processingState = ProcessingState.Streaming, error = null)
    }
    if (!hasConfiguration || targetConversationId == null) return
    try {
        submitRemote(targetConversationId, requestId, answer)
        stateFlow.update { state ->
            if (ownsPrompt(state)) state.copy(userQuestionQueue = state.userQuestionQueue.drop(1)) else state
        }
    } catch (e: Exception) {
        if (e is kotlinx.coroutines.CancellationException) throw e
        stateFlow.update { state ->
            if (ownsPrompt(state)) state.copy(processingState = snapshot.processingState, error = e.message ?: fallbackErrorMessage)
            else state
        }
    } finally {
        stateFlow.update { state ->
            if (state.conversationId == snapshot.conversationId && state.submittingUserQuestionId == requestId) {
                state.copy(submittingUserQuestionId = null)
            } else state
        }
    }
}

internal fun shouldRestoreFailedHostPermission(
    state: ChatUiState,
    requestSessionId: String?,
    targetConversationId: String?,
    ownerConversationId: String?,
): Boolean {
    if (ownerConversationId != null && state.conversationId != ownerConversationId) return false
    val target = targetConversationId?.takeIf(String::isNotBlank)
    val requested = requestSessionId?.takeIf(String::isNotBlank)
    fun matches(id: String) = state.conversationId == id || state.v2SessionId == id
    return when {
        target != null && !matches(target) -> false
        requested != null -> matches(requested)
        else -> target != null || ownerConversationId != null
    }
}

internal fun isTerminalPermissionResolutionError(error: Throwable): Boolean {
    if (error is com.nola.data.remote.api.WebHostStatusException) {
        if (error.statusCode in setOf(404, 409, 410)) return true
        if (error.errorCode?.lowercase() in setOf("conflict", "not_found", "gone", "expired", "permission_expired", "permission_not_pending", "already_resolved")) return true
    }
    if (error is io.ktor.client.plugins.ResponseException && error.response.status.value in setOf(404, 409, 410)) return true
    val message = error.message?.lowercase().orEmpty()
    return listOf("no longer pending", "already resolved", "expired", "not pending", "(409)", "http 409", "status 409", "(410)", "http 410", "status 410", "(404)", "http 404", "status 404").any { it in message }
}

internal fun restoreFailedHostPermissionIfCurrent(
    stateFlow: MutableStateFlow<ChatUiState>,
    permissionSession: ChatPermissionSession,
    request: HostAgentPermissionRequest,
    targetConversationId: String?,
    ownerConversationId: String?,
    errorMessage: String,
): Boolean {
    if (!shouldRestoreFailedHostPermission(stateFlow.value, request.sessionId, targetConversationId, ownerConversationId)) return false
    permissionSession.prependHostRequest(request)
    val restored = permissionSession.hostRequests()
    stateFlow.update { it.copy(processingState = ProcessingState.Streaming, hostPermissionQueue = restored, error = errorMessage) }
    return true
}

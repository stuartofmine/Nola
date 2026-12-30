package com.nola.core

import android.content.Context
import com.nola.data.local.*
import com.nola.data.local.datastore.*
import com.nola.data.repository.ModelRepository
import com.nola.data.repository.ScheduledActionRepository
import com.nola.util.DiagnosticLog
import com.nola.domain.model.*
import com.nola.llm.ModelService
import com.nola.llm.local.DeviceModelStore
import com.nola.llm.provider.LocalLlamaProvider
import com.nola.llm.provider.OpenAiProvider
import com.nola.work.MemoryWorkerScheduler
import dagger.hilt.android.qualifiers.ApplicationContext
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.*

data class AndroidAgentTurnRequest(
    val model: AndroidTurnModelSnapshot, val sessionId: String, val input: String,
    val history: List<AgentCoreMessage> = emptyList(), val tools: List<JsonElement>, val toolPlan: AgentCoreAndroidToolPlan,
    val inputOrigin: DeviceAgentInputOrigin = DeviceAgentInputOrigin.INTERACTIVE_USER,
    val preparedReferences: List<AgentCoreMessage> = emptyList(),
    val responseStyle: String? = null, val customSystemPrompt: String? = null, val enableThinking: Boolean? = null,
    val attachments: List<ModelAttachment> = emptyList(), val canonicalTurn: AndroidCanonicalTurnDescriptor,
    val resultEgressAuthorized: Boolean = false,
    val delegationEnabled: Boolean = false, val planMode: Boolean? = null,
    val goalInstruction: JsonObject? = null,
)

class AndroidAgentTurnHandle internal constructor(
    internal val coreSessionId: String, val events: Flow<DeviceAgentCoordinatorEvent>,
    private val coreCancelledFlag: AtomicBoolean, private val interactionBridge: CoreTurnInteractionBridge = CoreTurnInteractionBridge(),
    private val cancelCore: () -> Unit = {},
) {
    suspend fun resolvePermission(decision: AndroidAgentPermissionDecision) = interactionBridge.resolve(decision)
    fun requestCancellation(reason: String = "user_requested"): Boolean {
        if (!coreCancelledFlag.compareAndSet(false, true)) return true
        // Signal the native owner first. Waking an approval waiter before that could
        // otherwise submit a denial and persist "failed" for a cancelled call.
        try { cancelCore() } finally { interactionBridge.cancelAll() }
        return true
    }
}

private const val FOLLOW_INTERVAL_MS = 120L

@Singleton
class AndroidAgentTurnService @Inject constructor(
    private val modelService: ModelService, private val modelRepository: ModelRepository,
    private val modelParametersStore: ModelParametersStore, private val preferences: PreferenceDataStore,
    private val openAiProvider: OpenAiProvider, private val localLlamaProvider: LocalLlamaProvider,
    private val deviceModelStore: DeviceModelStore, private val memoryProfileDataStore: MemoryProfileDataStore,
    private val memoryWorkerScheduler: MemoryWorkerScheduler, private val dataTools: AndroidConversationDataTools,
    private val applicationRuntime: AndroidApplicationRuntime, private val automations: ScheduledActionRepository,
    @ApplicationContext context: Context,
) {
    internal val permissionBroker = AndroidAgentPermissionBroker(context)
    internal val hostExecutor = AndroidAgentHostExecutor(context, memoryProfileDataStore)
    private val memoryWorker = AndroidCanonicalMemoryWorkerService(applicationRuntime)
    private val applicationContext = context.applicationContext
    private val defaultModel = com.nola.data.local.AppDefaultModel(preferences, applicationRuntime)

    private fun localMainContext(id: String): Boolean {
        val record = applicationRuntime.loadConversationHeader(id) ?: return false
        return applicationRuntime.conversationSourceOwner(id) == ConversationSourceOwner.Local &&
            record.settingsJson?.let { NolaJson.Default.parseToJsonElement(it).jsonObject["agentRoomOwner"] } !is JsonObject &&
            applicationRuntime.loadConversationProjectionWindowV1(id, limit = 1).projection.taskChildOwner == null
    }

    fun toolPlan(
        sessionId: String, resultEgressAuthorized: Boolean,
        permissionMode: AndroidAgentPermissionMode = AndroidAgentPermissionMode.WorkspaceAuto, accessConversationId: String = sessionId,
    ): AgentCoreAndroidToolPlan = AgentCoreToolCatalog.plan(
        blockedTools = applicationRuntime.conversationAccess(accessConversationId).blockedTools,
        executionMode = AndroidAgentExecutionMode.DeviceLocal, permissionMode = permissionMode,
        permissionBroker = permissionBroker, executor = hostExecutor, identity = permissionBroker.runtimeIdentity(sessionId),
        resultEgressAuthorized = resultEgressAuthorized,
        uiToolSchema = applicationRuntime.execute(buildJsonObject { put("type", "read_ui_capability") }).jsonObject.getValue("model_tool"),
    )

    suspend fun start(request: AndroidAgentTurnRequest): AndroidAgentTurnHandle {
        check(CoreAgentTurnClient.isAvailable) { "Rust Core agent turn runtime is unavailable" }
        val model = request.model
        val params = model.parameters
        val prompt = CoreAgentPromptComposer.compose(AndroidSystemPrompt.agentFragments(applicationContext, request.responseStyle ?: params.responseStyle, ""))
        val mainSel = request.canonicalTurn.mainExpertSelection?.let {
            require(localMainContext(request.canonicalTurn.conversationId))
            AgentCoreContextComponent("main_expert_selection", "nola.main-expert-selection", it)
        }
        // Reference data is already bounded by Core in preparedReferences. Only append
        // turn-specific instructions here, never their unbounded input components.
        val coreComponents = listOfNotNull(mainSel,
            AndroidSystemPrompt.customInstructionComponent(request.customSystemPrompt ?: params.customSystemPrompt))
        val planMode = request.planMode ?: runCatching { applicationRuntime.conversationRuntimeSnapshot(request.canonicalTurn.conversationId).control.planMode }.getOrDefault(false)
        val started = AndroidCoreAgentTurnRunner.startTurn(
            permissionBroker, dataTools, applicationRuntime, hostExecutor, request, model, prompt.rendered,
            request.enableThinking ?: params.enableThinking, coreComponents, request.preparedReferences, planMode,
        )
        return AndroidAgentTurnHandle(
            request.canonicalTurn.conversationId,
            flow {
                emitAll(started.events)
                memoryWorkerScheduler.enqueue(request.canonicalTurn.conversationId)
                // The turn may have written an automation while the app is in the background.
                try {
                    automations.sync()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    DiagnosticLog.w("ScheduledActions", "Automations could not be followed after a turn", error)
                }
            },
            started.cancelledFlag, started.interactionBridge,
        ) { started.sessionRef.get()?.cancel() }
    }

    /**
     * A turn that this screen did not start, for example a scheduled task. Core runs it. Its reply is shown
     * as it grows, and Stop reaches it, both by its identity only.
     */
    fun follow(turn: AndroidCanonicalTurnDescriptor): AndroidAgentTurnHandle {
        val stopped = AtomicBoolean(false)
        fun ask(type: String, fields: JsonObjectBuilder.() -> Unit = {}) = applicationRuntime.executeQuery(buildJsonObject {
            put("type", type); put("conversation_id", turn.conversationId); put("run_id", turn.submissionId); fields()
        })
        val events = flow {
            var shown: JsonElement? = null
            var asked = false
            while (true) {
                if (stopped.get() && !asked) {
                    asked = true
                    applicationRuntime.execute(stopRunCommand(turn.conversationId, turn.submissionId, turn.assistantMessageId))
                }
                // Read before its last text, so that nothing is missed at the end.
                val running = (ask("active_run") as? JsonObject)?.str("run_id") == turn.submissionId
                val heads = ask("local_run_assistant_journal_heads").jsonArray
                if (heads.isNotEmpty() && heads != shown) {
                    shown = heads
                    emit(DeviceAgentCoordinatorEvent.JournalPublications(heads.map { it.jsonObject }))
                }
                if (!running) break
                delay(FOLLOW_INTERVAL_MS)
            }
            emit(DeviceAgentCoordinatorEvent.Completed(
                loadAndroidCanonicalTerminalSeal(turn, turn.conversationId, applicationRuntime::executeQuery) ?: turn.withoutSeal("incomplete"),
            ))
        }.flowOn(Dispatchers.IO)
        return AndroidAgentTurnHandle(turn.conversationId, events, stopped)
    }

    suspend fun captureModel(model: ModelInfo, parameters: ModelParameters): AndroidTurnModelSnapshot = when (model.source) {
        ModelInfo.ModelSource.Cloud -> {
            val current = model.profileId?.let { pid ->
                modelRepository.listConfiguredModels().firstOrNull { it.profileId == pid && it.id == model.id }
                    ?: error("The selected cloud model profile is no longer available")
            } ?: model
            cloudTurnModelSnapshot(current, parameters, checkNotNull(modelRepository.getApiModelConfigFor(current, parameters)) {
                "The selected cloud model is not available on the configured endpoint"
            }, openAiProvider)
        }
        ModelInfo.ModelSource.Local -> {
            val l = localLlamaProvider.parameters
            check(localLlamaProvider.activeModel?.id == model.id && l.temperature == parameters.temperature && l.topP == parameters.topP &&
                l.topK == parameters.topK && l.maxContextTokens == parameters.maxContextTokens && l.maxCompletionTokens == parameters.maxCompletionTokens) {
                "The selected on-device model or parameters are no longer loaded. Load this model before sending."
            }
            AndroidTurnModelSnapshot(model, parameters, localLlamaProvider.clientForTurn(model.id, l), androidNativeModelRoute(model.id))
        }
        ModelInfo.ModelSource.WebHost -> error("Web-host execution requires its own host turn route")
    }

    suspend fun captureActiveModel(): AndroidTurnModelSnapshot {
        if (modelService.isPlaceholder) {
            val model = defaultModel.current(modelRepository.listConfiguredModels())
                ?: error(applicationContext.getString(com.nola.R.string.automation_error_no_default_model))
            return captureModel(model, modelParametersStore.loadParameters(checkNotNull(model.profileId)))
        }
        val source = when (modelService.currentModelSource) {
            "local" -> ModelInfo.ModelSource.Local; "cloud" -> ModelInfo.ModelSource.Cloud
            else -> error(applicationContext.getString(com.nola.R.string.automation_error_no_default_model))
        }
        val id = modelService.currentModelId; val pid = modelService.currentProfileId
        return captureModel(ModelInfo(id, id, source, profileId = pid), modelParametersStore.loadParameters(pid ?: id))
    }

    suspend fun runPendingMemoryWorkersReport(sessionId: String, maximumJobCount: Int = 2): AndroidMemoryWorkerRunReport {
        val model = captureActiveModel()
        val cfg = buildJsonObject {
            put("session_id", sessionId); put("model", model.model.id); put("memory_policy", automaticMemoryPolicyConfig())
            putJsonObject("context_window") {
                put("context_window_tokens", model.parameters.maxContextTokens)
                put("reserved_output_tokens", ModelParameterLimits.validatedOutputTokens(model.parameters.maxCompletionTokens))
            }
        }
        return memoryWorker.run(sessionId, cfg, TextAgentModelClient(model.client, enableThinking = false), maximumJobCount)
    }
}

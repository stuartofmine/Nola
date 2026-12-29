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
import java.util.concurrent.atomic.AtomicReference
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.*

data class AndroidAgentTurnRequest(
    val model: AndroidTurnModelSnapshot?, val sessionId: String, val input: String,
    val history: List<AgentCoreMessage> = emptyList(), val tools: List<JsonElement>, val toolPlan: AgentCoreAndroidToolPlan,
    val config: AgentCoreRuntimeConfig? = null, val inputOrigin: DeviceAgentInputOrigin = DeviceAgentInputOrigin.INTERACTIVE_USER,
    val preparedReferences: List<AgentCoreMessage> = emptyList(),
    val responseStyle: String? = null, val customSystemPrompt: String? = null, val enableThinking: Boolean? = null,
    val attachments: List<ModelAttachment> = emptyList(), val canonicalTurn: AndroidCanonicalTurnDescriptor,
    val recoverExistingRun: Boolean = false, val resultEgressAuthorized: Boolean = false,
    val delegationEnabled: Boolean = false, val planMode: Boolean? = null,
    val goalInstruction: JsonObject? = null,
)

class AndroidAgentTurnHandle internal constructor(
    internal val coreSessionId: String, val events: Flow<DeviceAgentCoordinatorEvent>,
    private val coreSessionRef: AtomicReference<CoreAgentTurnSession?>,
    private val coreCancelledFlag: AtomicBoolean, private val interactionBridge: CoreTurnInteractionBridge,
) {
    suspend fun resolvePermission(decision: AndroidAgentPermissionDecision) = interactionBridge.resolve(decision)
    fun requestCancellation(reason: String = "user_requested"): Boolean {
        if (!coreCancelledFlag.compareAndSet(false, true)) return true
        // Signal the native owner first. Waking an approval waiter before that could
        // otherwise submit a denial and persist "failed" for a cancelled call.
        try { coreSessionRef.get()?.cancel() } finally { interactionBridge.cancelAll() }
        return true
    }
}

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
        val model = request.model ?: captureActiveModel()
        val params = model.parameters
        val prompt = CoreAgentPromptComposer.compose(AndroidSystemPrompt.agentFragments(applicationContext, request.responseStyle ?: params.responseStyle, ""))
        val isEditedResend = request.canonicalTurn.editedResendOperationId != null
        require(!isEditedResend || (!request.recoverExistingRun && request.history.isEmpty() && request.attachments.isEmpty() &&
            request.preparedReferences.isEmpty() && model.editedResendModel != null)) {
            "Edited resend requires a fresh isolated input"
        }
        val expertDefs = applicationRuntime.expertChildInstructions(request.canonicalTurn.conversationId, request.canonicalTurn.submissionId)
        val defComponents = expertDefs.orEmpty().map {
            require(invocationSha256(it.content) == it.contentSha256) { "Original instruction definition digest changed" }
            AgentCoreContextComponent("prompt_template", it.componentId, JsonPrimitive(it.content), AgentCoreContextComponentSource(platform = "android", title = "Expert instructions"))
        }
        require(expertDefs == null || request.preparedReferences.none { it.contextKind == "prompt_template" }) {
            "Expert instructions must enter once through the authorized source manifest"
        }
        val mainSel = request.canonicalTurn.mainExpertSelection?.let {
            require(localMainContext(request.canonicalTurn.conversationId) && !request.recoverExistingRun && !isEditedResend)
            AgentCoreContextComponent("main_expert_selection", "nola.main-expert-selection", it)
        }
        // Reference data is already bounded by Core in preparedReferences. Only append
        // turn-specific instructions here, never their unbounded input components.
        val coreComponents = listOfNotNull(mainSel) + if (isEditedResend || expertDefs != null) defComponents else {
            listOfNotNull(AndroidSystemPrompt.customInstructionComponent(request.customSystemPrompt ?: params.customSystemPrompt))
        }
        val planMode = request.planMode ?: runCatching { applicationRuntime.conversationRuntimeSnapshot(request.canonicalTurn.conversationId).control.planMode }.getOrDefault(false)
        val started = AndroidCoreAgentTurnRunner.startTurn(
            permissionBroker, dataTools, applicationRuntime, hostExecutor, request, model, prompt.rendered,
            request.enableThinking ?: params.enableThinking, coreComponents, request.preparedReferences, isEditedResend, planMode,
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
            started.sessionRef, started.cancelledFlag, started.interactionBridge,
        )
    }

    fun recoveryDescriptor(conversationId: String, conversationTitle: String, runId: String): AndroidCanonicalTurnDescriptor =
        loadAndroidRecoveryDescriptor(conversationId, conversationTitle, runId, applicationRuntime::executeQuery)

    fun hasDetachedModelDelivery(runId: String): Boolean {
        val result = applicationRuntime.executeQuery(buildJsonObject { put("type", "load_committed_host_requests"); put("run_id", runId) }).jsonObject
        require(result["run_id"] == JsonPrimitive(runId))
        return result.getValue("requests").jsonArray.any { e ->
            val r = e.jsonObject
            r.obj("payload")?.get("type") == JsonPrimitive("model_stream") && (r["delivery"] is JsonObject || r["attempt_started"] == JsonPrimitive(true))
        }
    }

    fun stopRecoveredRun(conversationId: String, runId: String) {
        fun foreground() = applicationRuntime.executeQuery(buildJsonObject { put("type", "active_run"); put("conversation_id", conversationId) }) as? JsonObject
        val owner = foreground() ?: return
        require(owner["run_id"] == JsonPrimitive(runId) && owner["kind"] == JsonPrimitive("conversation"))
        val assistant = owner.getValue("assistant_message_id").jsonPrimitive.content
        check(applicationRuntime.pendingConversationCommand(conversationId) == null &&
            applicationRuntime.pendingUnknownEffectDecision(conversationId) == null &&
            applicationRuntime.inspectUnknownEffectRecovery(conversationId, runId, assistant)?.targets.isNullOrEmpty())
        applicationRuntime.execute(buildJsonObject {
            put("type", "reduce_and_commit_active_submission")
            putJsonObject("input") {
                put("conversation_id", conversationId); put("expected_current_run_id", runId); put("run_id", runId)
                put("transition_id", UUID.randomUUID().toString()); put("invocation_config_digest", owner.getValue("invocation_config_digest"))
                put("committed_at_ms", System.currentTimeMillis())
                putJsonObject("submission") { put("type", "interrupt"); put("cancellation_id", UUID.randomUUID().toString()); put("reason", "user_requested") }
            }
        })
        check(foreground()?.get("run_id") != JsonPrimitive(runId))
    }

    fun inspectUnknownRecovery(descriptor: AndroidCanonicalTurnDescriptor): UnknownEffectRecoveryInspection? {
        val observed = applicationRuntime.executeQuery(buildJsonObject {
            put("type", "inspect_run_recovery"); put("conversation_id", descriptor.conversationId)
            put("expected_run_id", descriptor.submissionId); put("assistant_message_id", descriptor.assistantMessageId)
        }).jsonObject
        require(observed.str("conversation_id") == descriptor.conversationId && observed.str("run_id") == descriptor.submissionId && observed.str("assistant_message_id") == descriptor.assistantMessageId)
        val facts = observed.getValue("observation").jsonObject
        require(facts.str("state") == "active" && facts["source_host_id"] == JsonNull) { "Recovery decisions belong to the execution Host" }
        return applicationRuntime.inspectUnknownEffectRecovery(descriptor.conversationId, descriptor.submissionId, descriptor.assistantMessageId)
    }

    fun pendingUnknownRecovery(conversationId: String) = applicationRuntime.pendingUnknownEffectDecision(conversationId)
    fun submitUnknownRecovery(decision: UnknownEffectRecoveryDecision, requestId: String) = applicationRuntime.submitUnknownEffectDecision(decision, requestId)
    fun recoverUnknownRecovery(expected: PendingUnknownEffectRecovery) = applicationRuntime.recoverPendingUnknownEffectDecision(expected)

    fun unknownRecoveryTerminal(conversationId: String, runId: String, expectedAssistant: String?): AndroidCanonicalRunTerminalSeal? {
        val raw = applicationRuntime.executeQuery(buildJsonObject { put("type", "local_assistant_run_terminal_seal"); put("conversation_id", conversationId); put("run_id", runId) })
        if (raw == JsonNull) return null
        val seal = raw.jsonObject
        val assistant = seal.getValue("identity").jsonObject.getValue("assistant_message_id").jsonPrimitive.content
        require(expectedAssistant == null || expectedAssistant == assistant)
        return loadAndroidCanonicalTerminalSeal(AndroidCanonicalTurnDescriptor(conversationId, "", runId, "", "", null, assistant), seal.getValue("core_session_id").jsonPrimitive.content) { raw }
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

    suspend fun captureEditedResendModel(frozen: AndroidFrozenResendModel): AndroidTurnModelSnapshot {
        require(frozen.version == ANDROID_HOST_INVOCATION_BINDING_VERSION && frozen.fallbacks.isEmpty()) { "The original model route is unsupported by this Android Host" }
        val cap = frozen.modelCapability
        val capId = cap.getValue("profile_id").jsonPrimitive.content
        val capRev = cap.getValue("revision").jsonPrimitive.long
        val capVision = cap.getValue("vision_input").jsonPrimitive.boolean
        val capStream = cap.getValue("stream_text").jsonPrimitive.boolean
        val parameters = frozenAndroidParameters(
            buildJsonObject { put("generation", frozen.generation) },
            buildJsonObject { put("context_window_tokens", cap.getValue("context_window_tokens").jsonPrimitive.int); put("reserved_output_tokens", frozen.generation.getValue("max_output_tokens")) },
        )
        require(parameters.maxCompletionTokens <= cap.getValue("max_output_tokens").jsonPrimitive.int)
        val candidates = when (frozen.primary.getValue("kind").jsonPrimitive.content) {
            "http" -> modelRepository.listConfiguredModels()
            "native" -> {
                require(frozen.primary.getValue("adapter").jsonPrimitive.content == "llama_cpp")
                val id = frozen.primary.getValue("model_id").jsonPrimitive.content
                require(deviceModelStore.installedModels().any { it.id == id }) { "The original on-device model is not installed" }
                listOf(ModelInfo(id, id, ModelInfo.ModelSource.Local))
            }
            else -> error("The original model route is unsupported by this Android Host")
        }
        val matches = candidates.mapNotNull { c ->
            if (capId != "android-text-adapter-v1:${c.source.name}:${c.selectionId}" || capRev != (c.profileRevision ?: 1)) return@mapNotNull null
            val outField = when (frozen.primary.str("output_token_field")) {
                "max_tokens" -> ChatOutputTokenField.MaxTokens
                "max_completion_tokens", "max_output_tokens", null -> ChatOutputTokenField.MaxCompletionTokens
                else -> error("Unsupported original output token field")
            }
            val orig = c.copy(isVisionModel = capVision, executionCapabilities = ModelExecutionCapabilities(
                toolCalls = cap.getValue("native_tool_calls").jsonPrimitive.boolean, imageInput = capVision,
                reasoning = cap.getValue("reasoning").jsonPrimitive.boolean,
                samplingParameters = frozen.generation.getValue("sampling_override").jsonPrimitive.boolean, chatOutputTokenField = outField,
            ))
            val captured = try {
                if (orig.source == ModelInfo.ModelSource.Cloud) cloudTurnModelSnapshot(orig, parameters, modelRepository.getApiModelConfigFor(c) ?: return@mapNotNull null, openAiProvider)
                else captureModel(orig, parameters)
            } catch (cancel: CancellationException) { throw cancel } catch (_: Exception) { return@mapNotNull null }
            if (capStream != captured.client.supportsNativeEventStream) return@mapNotNull null
            val actual = prepareInvocation(captured, parameters.enableThinking)
            if (actual["primary"] == frozen.primary && actual["generation"] == frozen.generation && actual["output_admission"] == frozen.outputAdmission) captured.copy(editedResendModel = frozen) else null
        }
        require(matches.size == 1) {
            if (matches.isEmpty()) "The original model or its current credential authorization has changed"
            else "The original model matches multiple authorized profiles; select an unambiguous configuration"
        }
        val selected = matches.single()
        val guarded = GuardedTurnModelClient(selected.client) {
            if (selected.model.source == ModelInfo.ModelSource.Cloud) {
                val cur = modelRepository.listConfiguredModels().singleOrNull {
                    it.selectionId == selected.model.selectionId && it.id == selected.model.id && it.profileRevision == selected.model.profileRevision
                } ?: error("The original model authorization changed")
                val endpoint = checkNotNull(modelRepository.getApiModelConfigFor(cur)) { "The original model credential authorization was revoked" }
                require(cloudTurnModelSnapshot(selected.model, selected.parameters, endpoint, openAiProvider).route == frozen.primary) { "The original model credential or endpoint changed" }
            } else captureModel(selected.model, selected.parameters)
        }
        return selected.copy(client = guarded)
    }

    private fun prepareInvocation(model: AndroidTurnModelSnapshot, thinking: Boolean): JsonObject {
        val route = checkNotNull(model.route) { "Model has no admitted execution route" }
        val output = applicationRuntime.execute(buildJsonObject {
            put("type", "admit_host_output")
            put("routes", buildJsonArray {
                add(buildJsonObject { put("route", route); put("max_input_tokens", JsonNull); put("max_output_tokens", JsonNull); put("max_total_tokens", JsonNull) })
            })
            putJsonObject("preference") { put("explicit", model.parameters.maxCompletionTokens) }
        }).jsonObject
        require(output.getValue("resolved").jsonObject.getValue("tokens").jsonPrimitive.int == model.parameters.maxCompletionTokens)
        model.editedResendModel?.let { orig ->
            require(output == orig.outputAdmission && model.route == orig.primary && model.invocationGeneration(thinking) == orig.generation) {
                "The original model invocation changed before admission"
            }
        }
        return buildJsonObject {
            put("primary", output.getValue("routes").jsonArray.single().jsonObject.getValue("route"))
            put("generation", model.invocationGeneration(thinking)); put("output_admission", output)
            put("model_capabilities", NolaJson.Default.encodeToJsonElement(ModelExecutionCapabilities.serializer(), model.model.executionCapabilities))
        }
    }

    suspend fun captureActiveModel(): AndroidTurnModelSnapshot {
        if (modelService.isPlaceholder) {
            val model = defaultModel.current(modelRepository.listConfiguredModels())
                ?: error("No API model has been explicitly selected for background execution")
            return captureModel(model, modelParametersStore.loadParameters(checkNotNull(model.profileId)))
        }
        val source = when (modelService.currentModelSource) {
            "local" -> ModelInfo.ModelSource.Local; "cloud" -> ModelInfo.ModelSource.Cloud
            else -> error("No device/API model is activated for background work")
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

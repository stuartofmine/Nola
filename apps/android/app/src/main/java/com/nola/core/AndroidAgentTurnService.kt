package com.nola.core

import android.content.Context
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.conversationSourceOwner
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.data.local.datastore.ModelParametersStore
import com.nola.data.local.expertChildInstructions
import com.nola.data.repository.ModelRepository
import com.nola.domain.model.ModelAttachment
import com.nola.domain.model.ModelInfo
import com.nola.llm.ModelService
import com.nola.work.MemoryWorkerScheduler
import dagger.hilt.android.qualifiers.ApplicationContext
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.flow
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put

data class AndroidAgentTurnRequest(
    val model: AndroidTurnModelSnapshot?,
    val sessionId: String,
    val input: String,
    val history: List<AgentCoreMessage> = emptyList(),
    val tools: List<JsonElement>,
    val toolPlan: AgentCoreAndroidToolPlan,
    val config: AgentCoreRuntimeConfig? = null,
    val inputOrigin: DeviceAgentInputOrigin = DeviceAgentInputOrigin.INTERACTIVE_USER,
    val turnContextComponents: List<AgentCoreContextComponent> = emptyList(),
    val preparedReferences: List<AgentCoreMessage> = emptyList(),
    val responseStyle: String? = null,
    val customSystemPrompt: String? = null,
    val enableThinking: Boolean? = null,
    val attachments: List<ModelAttachment> = emptyList(),
    val canonicalTurn: AndroidCanonicalTurnDescriptor,
    val recoverExistingRun: Boolean = false,
    val resultEgressAuthorized: Boolean = false,
    val delegationEnabled: Boolean = false,
    val planMode: Boolean? = null,
)

class AndroidAgentTurnHandle internal constructor(
    internal val coreSessionId: String,
    val events: Flow<DeviceAgentCoordinatorEvent>,
    private val coreSessionRef: AtomicReference<CoreAgentTurnSession?>,
    private val coreCancelledFlag: AtomicBoolean,
    private val interactionBridge: CoreTurnInteractionBridge,
) {
    suspend fun resolvePermission(decision: AndroidAgentPermissionDecision) {
        interactionBridge.resolve(decision)
    }

    fun requestCancellation(reason: String = "user_requested"): Boolean {
        coreCancelledFlag.set(true)
        interactionBridge.cancelAll()
        coreSessionRef.get()?.cancel()
        return true
    }
}

@Singleton
class AndroidAgentTurnService @Inject constructor(
    private val modelService: ModelService,
    private val modelRepository: ModelRepository,
    private val modelParametersStore: ModelParametersStore,
    private val preferences: com.nola.data.local.datastore.PreferenceDataStore,
    private val openAiProvider: com.nola.llm.provider.OpenAiProvider,
    private val localLlamaProvider: com.nola.llm.provider.LocalLlamaProvider,
    private val deviceModelStore: com.nola.llm.local.DeviceModelStore,
    private val memoryProfileDataStore: MemoryProfileDataStore,
    private val memoryWorkerScheduler: MemoryWorkerScheduler,
    private val dataTools: AndroidConversationDataTools,
    private val applicationRuntime: AndroidApplicationRuntime,
    @ApplicationContext context: Context,
) {
    internal val permissionBroker = AndroidAgentPermissionBroker(context)
    internal val hostExecutor = AndroidAgentHostExecutor(context, memoryProfileDataStore)
    private val memoryWorker = AndroidCanonicalMemoryWorkerService(applicationRuntime)
    private val applicationContext = context.applicationContext

    private fun localMainContext(id: String): Boolean {
        val record = applicationRuntime.loadConversationHeader(id) ?: return false
        return applicationRuntime.conversationSourceOwner(id) == com.nola.data.local.ConversationSourceOwner.Local &&
            record.settingsJson?.let { Json.parseToJsonElement(it).jsonObject["agentRoomOwner"] } !is JsonObject &&
            applicationRuntime.loadConversationProjectionWindowV1(id, limit = 1).projection.taskChildOwner == null
    }

    fun toolPlan(
        sessionId: String,
        resultEgressAuthorized: Boolean,
        permissionMode: AndroidAgentPermissionMode = AndroidAgentPermissionMode.WorkspaceAuto,
        accessConversationId: String = sessionId,
    ): AgentCoreAndroidToolPlan = AgentCoreToolCatalog.plan(
        blockedTools = applicationRuntime.conversationAccess(accessConversationId).blockedTools,
        executionMode = AndroidAgentExecutionMode.DeviceLocal,
        permissionMode = permissionMode,
        permissionBroker = permissionBroker,
        executor = hostExecutor,
        identity = permissionBroker.runtimeIdentity(sessionId),
        resultEgressAuthorized = resultEgressAuthorized,
        uiToolSchema = applicationRuntime.execute(buildJsonObject { put("type", "read_ui_capability") })
            .jsonObject.getValue("model_tool"),
    )

    suspend fun start(request: AndroidAgentTurnRequest): AndroidAgentTurnHandle {
        check(CoreAgentTurnClient.isAvailable) { "Rust Core agent turn runtime is unavailable" }
        val model = request.model ?: captureActiveModel()
        val parameters = model.parameters
        val thinking = request.enableThinking ?: parameters.enableThinking
        val promptComposition = CoreAgentPromptComposer.compose(
            AndroidSystemPrompt.agentFragments(
                context = applicationContext,
                responseStyle = request.responseStyle ?: parameters.responseStyle,
                customSystemPrompt = "",
            ),
        )
        val isEditedResend = request.canonicalTurn.editedResendOperationId != null
        require(
            !isEditedResend || (!request.recoverExistingRun && request.history.isEmpty() &&
                request.attachments.isEmpty() && request.turnContextComponents.isEmpty() &&
                request.preparedReferences.isEmpty() && model.editedResendModel != null),
        ) {
            "Edited resend requires a fresh isolated input"
        }
        val expertDefinitions = applicationRuntime.expertChildInstructions(
            request.canonicalTurn.conversationId,
            request.canonicalTurn.submissionId,
        )
        val definitionComponents = expertDefinitions.orEmpty().map {
            require(invocationSha256(it.content) == it.contentSha256) {
                "Original instruction definition digest changed"
            }
            AgentCoreContextComponent(
                kind = "prompt_template",
                id = it.componentId,
                content = JsonPrimitive(it.content),
                source = AgentCoreContextComponentSource(platform = "android", title = "Expert instructions"),
            )
        }
        require(expertDefinitions == null || request.turnContextComponents.none { it.kind == "prompt_template" }) {
            "Expert instructions must enter once through the authorized source manifest"
        }
        val mainSelection = request.canonicalTurn.mainExpertSelection?.let {
            require(localMainContext(request.canonicalTurn.conversationId) && !request.recoverExistingRun && !isEditedResend)
            AgentCoreContextComponent(
                kind = "main_expert_selection",
                id = "nola.main-expert-selection",
                content = it,
            )
        }
        val coreTurnComponents = listOfNotNull(mainSelection) + if (isEditedResend) {
            definitionComponents
        } else {
            request.turnContextComponents + if (expertDefinitions != null) {
                definitionComponents
            } else {
                listOfNotNull(AndroidSystemPrompt.customInstructionComponent(request.customSystemPrompt ?: parameters.customSystemPrompt))
            }
        }
        val effectivePlanMode = request.planMode ?: runCatching {
            applicationRuntime.conversationRuntimeSnapshot(request.canonicalTurn.conversationId).control.planMode
        }.getOrDefault(false)

        val started = AndroidCoreAgentTurnRunner.startTurn(
            dataTools = dataTools,
            permissionBroker = permissionBroker,
            applicationRuntime = applicationRuntime,
            hostExecutor = hostExecutor,
            request = request,
            model = model,
            systemPrompt = promptComposition.rendered,
            enableThinking = thinking,
            turnContextComponents = coreTurnComponents,
            preparedReferences = request.preparedReferences,
            isEditedResend = isEditedResend,
            planMode = effectivePlanMode,
        )
        return AndroidAgentTurnHandle(
            coreSessionId = request.canonicalTurn.conversationId,
            events = flow {
                emitAll(started.events)
                memoryWorkerScheduler.enqueue(request.canonicalTurn.conversationId)
            },
            coreSessionRef = started.sessionRef,
            coreCancelledFlag = started.cancelledFlag,
            interactionBridge = started.interactionBridge,
        )
    }

    /** Recovery does not require an active/current model selection. */
    fun recoveryDescriptor(conversationId: String, conversationTitle: String, runId: String): AndroidCanonicalTurnDescriptor =
        loadAndroidRecoveryDescriptor(conversationId, conversationTitle, runId, applicationRuntime::executeQuery)

    /** A new process cannot reconnect an existing provider response stream. */
    fun hasDetachedModelDelivery(runId: String): Boolean {
        val result = applicationRuntime.executeQuery(buildJsonObject {
            put("type", "load_committed_host_requests")
            put("run_id", runId)
        }).jsonObject
        require(result["run_id"] == JsonPrimitive(runId))
        return result.getValue("requests").jsonArray.any { entry ->
            val request = entry.jsonObject
            request["payload"]?.jsonObject?.get("type") == JsonPrimitive("model_stream") &&
                (request["delivery"] is JsonObject || request["attempt_started"] == JsonPrimitive(true))
        }
    }

    fun stopRecoveredRun(conversationId: String, runId: String) {
        fun foreground() = applicationRuntime.executeQuery(buildJsonObject {
            put("type", "active_run")
            put("conversation_id", conversationId)
        }) as? JsonObject
        val owner = foreground() ?: return
        require(owner["run_id"] == JsonPrimitive(runId) && owner["kind"] == JsonPrimitive("conversation"))
        val assistant = owner.getValue("assistant_message_id").jsonPrimitive.content
        check(
            applicationRuntime.pendingConversationCommand(conversationId) == null &&
                applicationRuntime.pendingUnknownEffectDecision(conversationId) == null &&
                applicationRuntime.inspectUnknownEffectRecovery(conversationId, runId, assistant)?.targets.isNullOrEmpty(),
        )
        applicationRuntime.execute(buildJsonObject {
            put("type", "reduce_and_commit_active_submission")
            put("input", buildJsonObject {
                put("conversation_id", conversationId)
                put("expected_current_run_id", runId)
                put("run_id", runId)
                put("transition_id", java.util.UUID.randomUUID().toString())
                put("invocation_config_digest", owner.getValue("invocation_config_digest"))
                put("committed_at_ms", System.currentTimeMillis())
                put("submission", buildJsonObject {
                    put("type", "interrupt")
                    put("cancellation_id", java.util.UUID.randomUUID().toString())
                    put("reason", "user_requested")
                })
            })
        })
        check(foreground()?.get("run_id") != JsonPrimitive(runId))
    }

    fun inspectUnknownRecovery(descriptor: AndroidCanonicalTurnDescriptor): com.nola.data.local.UnknownEffectRecoveryInspection? {
        val observed = applicationRuntime.executeQuery(buildJsonObject {
            put("type", "inspect_run_recovery")
            put("conversation_id", descriptor.conversationId)
            put("expected_run_id", descriptor.submissionId)
            put("assistant_message_id", descriptor.assistantMessageId)
        }).jsonObject
        require(
            observed["conversation_id"]?.jsonPrimitive?.content == descriptor.conversationId &&
                observed["run_id"]?.jsonPrimitive?.content == descriptor.submissionId &&
                observed["assistant_message_id"]?.jsonPrimitive?.content == descriptor.assistantMessageId,
        )
        val facts = observed.getValue("observation").jsonObject
        require(facts["state"]?.jsonPrimitive?.content == "active" && facts["source_host_id"] == JsonNull) {
            "Recovery decisions belong to the execution Host"
        }
        return applicationRuntime.inspectUnknownEffectRecovery(
            descriptor.conversationId,
            descriptor.submissionId,
            descriptor.assistantMessageId,
        )
    }

    fun pendingUnknownRecovery(conversationId: String) = applicationRuntime.pendingUnknownEffectDecision(conversationId)
    fun submitUnknownRecovery(decision: com.nola.data.local.UnknownEffectRecoveryDecision, requestId: String) =
        applicationRuntime.submitUnknownEffectDecision(decision, requestId)
    fun recoverUnknownRecovery(expected: com.nola.data.local.PendingUnknownEffectRecovery) =
        applicationRuntime.recoverPendingUnknownEffectDecision(expected)

    fun unknownRecoveryTerminal(conversationId: String, runId: String, expectedAssistant: String?): AndroidCanonicalRunTerminalSeal? {
        val raw = applicationRuntime.executeQuery(buildJsonObject {
            put("type", "local_assistant_run_terminal_seal")
            put("conversation_id", conversationId)
            put("run_id", runId)
        })
        if (raw == JsonNull) return null
        val seal = raw.jsonObject
        val identity = seal.getValue("identity").jsonObject
        val assistant = identity.getValue("assistant_message_id").jsonPrimitive.content
        require(expectedAssistant == null || expectedAssistant == assistant)
        val descriptor = AndroidCanonicalTurnDescriptor(conversationId, "", runId, "", "", null, assistant)
        return loadAndroidCanonicalTerminalSeal(descriptor, seal.getValue("core_session_id").jsonPrimitive.content) { raw }
    }

    suspend fun captureModel(
        model: ModelInfo,
        parameters: com.nola.domain.model.ModelParameters,
    ): AndroidTurnModelSnapshot = when (model.source) {
        ModelInfo.ModelSource.Cloud -> {
            val current = model.profileId?.let { profileId ->
                modelRepository.listConfiguredModels().firstOrNull {
                    it.profileId == profileId && it.id == model.id
                } ?: error("The selected cloud model profile is no longer available")
            } ?: model
            cloudTurnModelSnapshot(
                current,
                parameters,
                checkNotNull(modelRepository.getApiModelConfigFor(current, parameters)) {
                    "The selected cloud model is not available on the configured endpoint"
                },
                openAiProvider,
            )
        }
        ModelInfo.ModelSource.Local -> {
            val loaded = localLlamaProvider.parameters
            check(
                localLlamaProvider.activeModel?.id == model.id &&
                    loaded.temperature == parameters.temperature && loaded.topP == parameters.topP &&
                    loaded.topK == parameters.topK && loaded.maxContextTokens == parameters.maxContextTokens &&
                    loaded.maxCompletionTokens == parameters.maxCompletionTokens,
            ) {
                "The selected on-device model or parameters are no longer loaded. Load this model before sending."
            }
            AndroidTurnModelSnapshot(
                model,
                parameters,
                localLlamaProvider.clientForTurn(model.id, localLlamaProvider.parameters),
                androidNativeModelRoute(model.id),
            )
        }
        ModelInfo.ModelSource.WebHost -> error("Web-host execution requires its own host turn route")
    }

    /** Rebuild only the exact original model. Current registry supplies authorization, never old policy. */
    suspend fun captureEditedResendModel(frozen: com.nola.data.local.AndroidFrozenResendModel): AndroidTurnModelSnapshot {
        require(frozen.version == ANDROID_HOST_INVOCATION_BINDING_VERSION && frozen.fallbacks.isEmpty()) {
            "The original model route is unsupported by this Android Host"
        }
        val cap = frozen.modelCapability
        val capId = cap.getValue("profile_id").jsonPrimitive.content
        val capRevision = cap.getValue("revision").jsonPrimitive.long
        val capNativeToolCalls = cap.getValue("native_tool_calls").jsonPrimitive.boolean
        val capReasoning = cap.getValue("reasoning").jsonPrimitive.boolean
        val capVisionInput = cap.getValue("vision_input").jsonPrimitive.boolean
        val capStreamText = cap.getValue("stream_text").jsonPrimitive.boolean
        val capContextWindow = cap.getValue("context_window_tokens").jsonPrimitive.int
        val capMaxOutput = cap.getValue("max_output_tokens").jsonPrimitive.int
        val parameters = frozenAndroidParameters(
            buildJsonObject { put("generation", frozen.generation) },
            buildJsonObject {
                put("context_window_tokens", capContextWindow)
                put("reserved_output_tokens", frozen.generation.getValue("max_output_tokens"))
            },
        )
        require(parameters.maxCompletionTokens <= capMaxOutput)
        val candidates = when (frozen.primary.getValue("kind").jsonPrimitive.content) {
            "http" -> modelRepository.listConfiguredModels()
            "native" -> {
                require(frozen.primary.getValue("adapter").jsonPrimitive.content == "llama_cpp")
                val id = frozen.primary.getValue("model_id").jsonPrimitive.content
                require(deviceModelStore.installedModels().any { it.id == id }) {
                    "The original on-device model is not installed"
                }
                listOf(ModelInfo(id, id, ModelInfo.ModelSource.Local))
            }
            else -> error("The original model route is unsupported by this Android Host")
        }
        val matches = mutableListOf<AndroidTurnModelSnapshot>()
        for (candidate in candidates) {
            if (capId != "android-text-adapter-v1:${candidate.source.name}:${candidate.selectionId}" ||
                capRevision != (candidate.profileRevision ?: 1)
            ) continue
            val outputField = when (frozen.primary["output_token_field"]?.jsonPrimitive?.content) {
                "max_tokens" -> com.nola.domain.model.ChatOutputTokenField.MaxTokens
                "max_completion_tokens", "max_output_tokens", null -> com.nola.domain.model.ChatOutputTokenField.MaxCompletionTokens
                else -> error("Unsupported original output token field")
            }
            val original = candidate.copy(
                isVisionModel = capVisionInput,
                executionCapabilities = com.nola.domain.model.ModelExecutionCapabilities(
                    toolCalls = capNativeToolCalls,
                    imageInput = capVisionInput,
                    reasoning = capReasoning,
                    samplingParameters = frozen.generation.getValue("sampling_override").jsonPrimitive.boolean,
                    chatOutputTokenField = outputField,
                ),
            )
            val captured = try {
                if (original.source == ModelInfo.ModelSource.Cloud) {
                    val endpoint = modelRepository.getApiModelConfigFor(candidate) ?: continue
                    cloudTurnModelSnapshot(original, parameters, endpoint, openAiProvider)
                } else {
                    captureModel(original, parameters)
                }
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                continue
            }
            if (capStreamText != captured.client.supportsNativeEventStream) continue
            val actual = prepareInvocation(captured, parameters.enableThinking)
            if (actual["primary"] == frozen.primary && actual["generation"] == frozen.generation &&
                actual["output_admission"] == frozen.outputAdmission
            ) {
                matches += captured.copy(editedResendModel = frozen)
            }
        }
        require(matches.size == 1) {
            if (matches.isEmpty()) "The original model or its current credential authorization has changed"
            else "The original model matches multiple authorized profiles; select an unambiguous configuration"
        }
        val selected = matches.single()
        val guarded = GuardedTurnModelClient(selected.client) {
            if (selected.model.source == ModelInfo.ModelSource.Cloud) {
                val current = modelRepository.listConfiguredModels().singleOrNull {
                    it.selectionId == selected.model.selectionId && it.id == selected.model.id &&
                        it.profileRevision == selected.model.profileRevision
                } ?: error("The original model authorization changed")
                val endpoint = checkNotNull(modelRepository.getApiModelConfigFor(current)) {
                    "The original model credential authorization was revoked"
                }
                val revalidated = cloudTurnModelSnapshot(selected.model, selected.parameters, endpoint, openAiProvider)
                require(revalidated.route == frozen.primary) { "The original model credential or endpoint changed" }
            } else {
                captureModel(selected.model, selected.parameters)
            }
        }
        return selected.copy(client = guarded)
    }

    internal data class GoalModelAdmission(val selection: JsonObject, val startConfiguration: JsonObject?)

    internal suspend fun goalModelAdmission(
        owner: String,
        model: ModelInfo,
        parameters: com.nola.domain.model.ModelParameters,
        thinking: Boolean,
        responseStyle: String,
        start: Boolean,
        agentMode: Boolean,
        permissionMode: AndroidAgentPermissionMode,
    ): GoalModelAdmission {
        val captured = captureModel(model, parameters)
        val invocation = prepareInvocation(captured, thinking)
        val selection = buildJsonObject {
            for (key in listOf("primary", "generation", "output_admission")) put(key, invocation.getValue(key))
        }
        return GoalModelAdmission(selection, null)
    }

    private fun prepareInvocation(model: AndroidTurnModelSnapshot, thinking: Boolean): JsonObject {
        val route = checkNotNull(model.route) { "Model has no admitted execution route" }
        val output = applicationRuntime.execute(buildJsonObject {
            put("type", "admit_host_output")
            put("routes", buildJsonArray {
                add(buildJsonObject {
                    put("route", route)
                    put("max_input_tokens", JsonNull)
                    put("max_output_tokens", JsonNull)
                    put("max_total_tokens", JsonNull)
                })
            })
            put("preference", buildJsonObject { put("explicit", model.parameters.maxCompletionTokens) })
        }).jsonObject
        require(output.getValue("resolved").jsonObject.getValue("tokens").jsonPrimitive.int == model.parameters.maxCompletionTokens)
        model.editedResendModel?.let { original ->
            require(
                output == original.outputAdmission && model.route == original.primary &&
                    model.invocationGeneration(thinking) == original.generation,
            ) { "The original model invocation changed before admission" }
        }
        return buildJsonObject {
            put("primary", output.getValue("routes").jsonArray.single().jsonObject.getValue("route"))
            put("generation", model.invocationGeneration(thinking))
            put("output_admission", output)
            put("model_capabilities", Json.encodeToJsonElement(com.nola.domain.model.ModelExecutionCapabilities.serializer(), model.model.executionCapabilities))
        }
    }

    suspend fun captureActiveModel(): AndroidTurnModelSnapshot {
        if (modelService.isPlaceholder) {
            val model = preferences.defaultModelSelection(modelRepository.listConfiguredModels())
                ?: error("No API model has been explicitly selected for background execution")
            return captureModel(model, modelParametersStore.loadParameters(checkNotNull(model.profileId)))
        }
        val id = modelService.currentModelId
        val source = when (modelService.currentModelSource) {
            "local" -> ModelInfo.ModelSource.Local
            "cloud" -> ModelInfo.ModelSource.Cloud
            else -> error("No device/API model is activated for background work")
        }
        val profileId = modelService.currentProfileId
        return captureModel(
            ModelInfo(id, id, source, profileId = profileId),
            modelParametersStore.loadParameters(profileId ?: id),
        )
    }

    suspend fun runPendingMemoryWorkersReport(
        sessionId: String,
        maximumJobCount: Int = 2,
    ): AndroidMemoryWorkerRunReport {
        val model = captureActiveModel()
        val parameters = model.parameters
        val coreConfig = buildJsonObject {
            put("session_id", sessionId)
            put("model", model.model.id)
            put("memory_policy", automaticMemoryPolicyConfig())
            put(
                "context_window",
                buildJsonObject {
                    put("context_window_tokens", parameters.maxContextTokens)
                    put(
                        "reserved_output_tokens",
                        com.nola.domain.model.ModelParameterLimits.validatedOutputTokens(parameters.maxCompletionTokens),
                    )
                },
            )
        }
        return memoryWorker.run(
            conversationId = sessionId,
            coreConfig = coreConfig,
            modelClient = TextAgentModelClient(
                client = model.client,
                enableThinking = false,
            ),
            maximumJobCount = maximumJobCount,
        )
    }
}

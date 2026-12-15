// SPDX-License-Identifier: Apache-2.0
package com.nola.core

import com.nola.domain.model.documentAttachments
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.domain.model.ModelAttachment
import com.nola.domain.model.ModelInput
import com.nola.domain.model.ModelWireProtocol
import com.nola.llm.LlmClient
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

internal class CoreTurnInteractionBridge {
    private val lock = Any()
    private val pendingApprovals = LinkedHashMap<String, CompletableDeferred<AndroidAgentPermissionDecision>>()
    private val pendingQuestions = LinkedHashMap<String, CompletableDeferred<AndroidAgentPermissionDecision>>()

    fun registerApproval(requestId: String): CompletableDeferred<AndroidAgentPermissionDecision> =
        synchronized(lock) {
            CompletableDeferred<AndroidAgentPermissionDecision>().also { pendingApprovals[requestId] = it }
        }

    fun registerQuestion(requestId: String): CompletableDeferred<AndroidAgentPermissionDecision> =
        synchronized(lock) {
            CompletableDeferred<AndroidAgentPermissionDecision>().also { pendingQuestions[requestId] = it }
        }

    fun removeApproval(requestId: String) {
        synchronized(lock) {
            pendingApprovals.remove(requestId)
        }
    }

    fun removeQuestion(requestId: String) {
        synchronized(lock) {
            pendingQuestions.remove(requestId)
        }
    }

    fun resolve(decision: AndroidAgentPermissionDecision): Boolean {
        val deferred = synchronized(lock) {
            pendingApprovals.remove(decision.requestId) ?: pendingQuestions.remove(decision.requestId)
        } ?: return false
        deferred.complete(decision)
        return true
    }

    fun cancelAll() {
        val drained = synchronized(lock) {
            val items = ArrayList<Pair<String, CompletableDeferred<AndroidAgentPermissionDecision>>>(
                pendingApprovals.size + pendingQuestions.size,
            )
            pendingApprovals.forEach { (id, deferred) -> items.add(id to deferred) }
            pendingApprovals.clear()
            pendingQuestions.forEach { (id, deferred) -> items.add(id to deferred) }
            pendingQuestions.clear()
            items
        }
        drained.forEach { (id, deferred) ->
            deferred.complete(
                AndroidAgentPermissionDecision(id, AndroidAgentPermissionUserDecision.Deny),
            )
        }
    }
}

internal data class CoreTurnStartResult(
    val sessionRef: AtomicReference<CoreAgentTurnSession?>,
    val cancelledFlag: AtomicBoolean,
    val interactionBridge: CoreTurnInteractionBridge,
    val events: Flow<DeviceAgentCoordinatorEvent>,
)

/**
 * Thin Android bridge onto Rust Core's unified `AgentEngine` multi-step turn pump
 * (`nola_core_agent_turn_*`).
 *
 * All remote LLM protocols, inline tool-call / thinking-tag parsing, multi-step tool loops,
 * `web_search` / `web_fetch` / `memory_*` / `skill_*`, compaction, policy, and SQLite journal
 * persistence execute natively inside Rust Core.
 */
internal object AndroidCoreAgentTurnRunner {
    private val rustNativeTools = setOf(
        "web_search",
        "web_fetch",
        "memory_search",
        "memory_store",
        "memory_delete",
        "skill_invoke",
    )

    fun buildRouteJson(
        model: AndroidTurnModelSnapshot,
        enableThinking: Boolean,
    ): JsonObject {
        val cfg = model.openAiConfig
        if (cfg != null) {
            val protocol = when (cfg.wireProtocol) {
                ModelWireProtocol.Responses -> "openai_responses"
                ModelWireProtocol.ChatCompletions -> "openai_chat"
                ModelWireProtocol.Anthropic -> "anthropic"
            }
            val reasoningEffort = if (enableThinking && cfg.executionCapabilities.reasoning) {
                cfg.reasoningSelection?.str("value") ?: "medium"
            } else {
                null
            }
            return buildJsonObject {
                put("protocol", protocol)
                put("endpoint", cfg.baseUrl)
                put("api_key", cfg.apiKey)
                put("model", cfg.model)
                put("max_output_tokens", cfg.maxCompletionTokens)
                put("context_window", model.parameters.maxContextTokens)
                if (cfg.executionCapabilities.samplingParameters) {
                    put("temperature", cfg.temperature.toDouble())
                    put("top_p", cfg.topP.toDouble())
                    cfg.topK?.let { put("top_k", it) }
                }
                reasoningEffort?.takeIf(String::isNotBlank)?.let { put("reasoning_effort", it) }
                putJsonObject("capabilities") {
                    put("toolCalls", cfg.executionCapabilities.toolCalls)
                    put("imageInput", cfg.executionCapabilities.imageInput)
                    put("reasoning", cfg.executionCapabilities.reasoning)
                    put("samplingParameters", cfg.executionCapabilities.samplingParameters)
                    put("streamReasoning", true)
                }
            }
        }
        return buildJsonObject {
            put("mode", "local_host")
            put("model", model.model.id.ifBlank { "local-device" })
            put("context_window", model.parameters.maxContextTokens)
            put("max_output_tokens", model.parameters.maxCompletionTokens)
        }
    }

    fun buildDeviceToolsJson(toolPlan: AgentCoreAndroidToolPlan): JsonArray = buildJsonArray {
        for (raw in toolPlan.tools) {
            val obj = raw as? JsonObject ?: continue
            val fn = (obj["function"] as? JsonObject) ?: obj
            val name = fn["name"]?.jsonPrimitive?.contentOrNull?.trim().orEmpty()
            if (name.isEmpty() || name in rustNativeTools || name in AndroidConversationDataTools.names) continue
            val description = fn["description"]?.jsonPrimitive?.contentOrNull.orEmpty()
            val parameters = fn["parameters"] ?: obj["input_schema"] ?: buildJsonObject {
                put("type", "object")
                putJsonObject("properties") {}
            }
            val effect = obj["effect"]?.jsonPrimitive?.contentOrNull ?: "read"
            val cap = obj["capability"]?.jsonPrimitive?.contentOrNull.orEmpty()
            val domain = when (cap) {
                "files_read" -> "files_read"
                "files_write" -> "files_write"
                "network" -> "network"
                else -> if (effect == "read") "system" else "process"
            }
            add(
                buildJsonObject {
                    put("name", name)
                    put("description", description)
                    put("parameters", parameters)
                    put("read_only", effect == "read")
                    put("domain", domain)
                    put("tier", "core")
                },
            )
        }
    }

    private fun composeEffectiveSystemPrompt(
        baseSystemPrompt: String,
        turnContextComponents: List<AgentCoreContextComponent>,
        preparedReferences: List<AgentCoreMessage>,
    ): String = buildString {
        if (baseSystemPrompt.isNotBlank()) {
            append(baseSystemPrompt.trim())
        }
        for (component in turnContextComponents) {
            val rendered = (component.content as? JsonPrimitive)?.contentOrNull
                ?: component.content.toString()
            if (rendered.isNotBlank()) {
                if (isNotEmpty()) append("\n\n")
                val header = component.source?.title?.takeIf { it.isNotBlank() } ?: component.kind
                if (header.isNotBlank()) {
                    append("[").append(header).append("]\n")
                }
                append(rendered.trim())
            }
        }
        for (ref in preparedReferences) {
            if (ref.content.isNotBlank()) {
                if (isNotEmpty()) append("\n\n")
                append(ref.content.trim())
            }
        }
    }

    fun buildMediaJson(attachments: List<ModelAttachment>): JsonArray = buildJsonArray {
        val seen = HashSet<String>()
        for ((index, attachment) in attachments.withIndex()) {
            val base64 = attachment.base64Data.trim()
            if (base64.isEmpty()) continue
            val mimeType = attachment.mimeType.trim().ifEmpty { "image/png" }
            val filename = attachment.name.trim().ifEmpty { "attachment_$index" }
            val dedupeKey = "$filename|$mimeType|${base64.take(64)}|${base64.length}"
            if (!seen.add(dedupeKey)) continue
            add(
                buildJsonObject {
                    put("bytes_base64", base64)
                    put("mime_type", mimeType)
                    put("filename", filename)
                },
            )
        }
    }

    fun startTurn(
        permissionBroker: AndroidAgentPermissionBroker,
        dataTools: AndroidConversationDataTools,
        applicationRuntime: AndroidApplicationRuntime,
        hostExecutor: AndroidAgentHostExecutor,
        request: AndroidAgentTurnRequest,
        model: AndroidTurnModelSnapshot,
        systemPrompt: String,
        enableThinking: Boolean,
        turnContextComponents: List<AgentCoreContextComponent> = emptyList(),
        preparedReferences: List<AgentCoreMessage> = emptyList(),
        isEditedResend: Boolean = false,
        planMode: Boolean = false,
    ): CoreTurnStartResult {
        val descriptor = request.canonicalTurn
        val permissionProfile = request.toolPlan.permissionMode.wireValue
        val effectiveSystemPrompt = composeEffectiveSystemPrompt(
            baseSystemPrompt = systemPrompt,
            turnContextComponents = turnContextComponents,
            preparedReferences = preparedReferences,
        )
        val cloud = model.model.source != com.nola.domain.model.ModelInfo.ModelSource.Local
        val mediaJson = buildMediaJson(request.attachments)
        val reqJson = buildJsonObject {
            put("conversation_id", descriptor.conversationId)
            put("run_id", descriptor.submissionId)
            put("user_message_id", descriptor.userMessageId)
            put("assistant_message_id", descriptor.assistantMessageId)
            put("prompt", request.input)
            descriptor.userContentJson?.let { put("user_content_json", it) }
            if (effectiveSystemPrompt.isNotBlank()) put("system_prompt", effectiveSystemPrompt)
            if (mediaJson.isNotEmpty()) put("media", mediaJson)
            val documents = request.attachments.documentAttachments()
            if (documents.isNotEmpty()) put("attachments", documents)
            put("resume", !isEditedResend)
            if (isEditedResend) {
                put("is_edited_resend", true)
                descriptor.editedResendOperationId?.let { put("edited_resend_operation_id", it) }
            }
            put("plan_mode", planMode)
            put("mobile_safe_builtins", true)
            put("publish_live_journal", true)
            put("persist_user_message", true)
            put("permission_profile", permissionProfile)
            put("stream", true)
            put("route", buildRouteJson(model, enableThinking))
            put("device_tools", buildDeviceToolsJson(request.toolPlan))
        }

        val sessionRef = AtomicReference<CoreAgentTurnSession?>(null)
        val cancelledFlag = AtomicBoolean(false)
        val interactionBridge = CoreTurnInteractionBridge()
        val localClient: LlmClient? = if (model.openAiConfig == null) model.client else null

        val events = flow {
            if (cancelledFlag.get()) {
                throw CancellationException("Turn cancelled before start")
            }
            val scoped = if (model.model.executionCapabilities.toolCalls) {
                dataTools.schemas(descriptor.conversationId, cloud)
            } else emptyList()
            val tools = (reqJson.getValue("device_tools") as JsonArray) + scoped
            val session = applicationRuntime.startAgentTurn(JsonObject(reqJson + ("device_tools" to JsonArray(tools))))
            sessionRef.set(session)
            if (cancelledFlag.get()) {
                session.cancel()
            }
            try {
                emit(DeviceAgentCoordinatorEvent.Admitted(descriptor.conversationId, descriptor.submissionId))
                var terminalEmitted = false
                session.events().collect { ev ->
                    when (ev) {
                        is CoreAgentTurnEvent.JournalCommitted -> {
                            val cursor = ev.frame["through"]?.jsonObject
                            if (cursor != null) {
                                emit(DeviceAgentCoordinatorEvent.JournalPublications(listOf(cursor)))
                            }
                        }
                        is CoreAgentTurnEvent.DeviceToolRequest -> {
                            if (ev.toolName in AndroidConversationDataTools.names) {
                                val result = dataTools.call(descriptor.conversationId, cloud, ev.toolName, ev.arguments)
                                session.respondDeviceTool(ev.requestId, result.output, result.error, result.code, result.summary)
                                return@collect
                            }
                            val cap = resolveCapability(ev.toolName, request.toolPlan)
                            val callReq = AndroidAgentHostCallRequest(
                                callId = ev.requestId,
                                toolName = ev.toolName,
                                capability = cap,
                                arguments = ev.arguments,
                                grant = null,
                            )
                            val result = hostExecutor.execute(callReq, request.toolPlan)
                            session.respondDeviceTool(
                                requestId = ev.requestId,
                                output = result.output,
                                isError = result.isError,
                            )
                        }
                        is CoreAgentTurnEvent.LocalModelRequest -> {
                            handleLocalModelRequest(session, ev, localClient)
                        }
                        is CoreAgentTurnEvent.ApprovalRequest -> {
                            check((ev.conversationId == null || ev.conversationId == descriptor.conversationId) &&
                                (ev.runId == null || ev.runId == descriptor.submissionId)) {
                                permissionBroker.inactiveApprovalMessage
                            }
                            val permReq = AndroidAgentPermissionRequest(
                                allowConversation = ev.allowSessionGrant,
                                requestId = ev.requestId,
                                callId = ev.requestId,
                                toolName = ev.tool,
                                capability = "none",
                                authorization = "none",
                                rationale = ev.reason.ifBlank { ev.tool },
                                scope = ev.arguments?.toString(),
                                targetPreview = ev.targetPreview,
                                allowsInstruction = false,
                            )
                            val deferred = interactionBridge.registerApproval(ev.requestId)
                            val decision = try {
                                permissionBroker.bindCoreConfirmation(permReq)
                                emit(DeviceAgentCoordinatorEvent.PermissionRequested(permReq))
                                val remaining = ev.expiresAtMs - System.currentTimeMillis()
                                kotlinx.coroutines.withTimeoutOrNull(remaining.coerceAtMost(300_000L)) {
                                    deferred.await()
                                }
                            } finally {
                                permissionBroker.clearPermissionRequest(ev.requestId)
                                interactionBridge.removeApproval(ev.requestId)
                            }
                            val accepted = session.respondApproval(ev.requestId, descriptor.conversationId,
                                decision?.decision ?: AndroidAgentPermissionUserDecision.Deny)
                            check(accepted || cancelledFlag.get()) { permissionBroker.inactiveApprovalMessage }
                        }
                        is CoreAgentTurnEvent.UserQuestion -> {
                            val deferred = interactionBridge.registerQuestion(ev.requestId)
                            val permReq = AndroidAgentPermissionRequest(
                                allowConversation = false,
                                requestId = ev.requestId,
                                callId = ev.requestId,
                                toolName = "request_user_input",
                                capability = "user_question",
                                authorization = "confirm",
                                rationale = ev.question,
                                scope = ev.options.takeIf { it.isNotEmpty() }?.joinToString(" | "),
                                allowsInstruction = true,
                                originKind = "user_question",
                            )
                            emit(DeviceAgentCoordinatorEvent.PermissionRequested(permReq))
                            val decision = try {
                                deferred.await()
                            } finally {
                                interactionBridge.removeQuestion(ev.requestId)
                            }
                            when {
                                decision.decision == AndroidAgentPermissionUserDecision.ProvideInstruction &&
                                    !decision.instruction.isNullOrBlank() -> {
                                    session.respondUserQuestion(ev.requestId, answer = decision.instruction, cancelled = false)
                                }
                                decision.isAllowed -> {
                                    session.respondUserQuestion(
                                        ev.requestId,
                                        answer = ev.options.firstOrNull() ?: "yes",
                                        cancelled = false,
                                    )
                                }
                                else -> {
                                    session.respondUserQuestion(ev.requestId, answer = null, cancelled = true)
                                }
                            }
                        }
                        is CoreAgentTurnEvent.TurnCompleted -> {
                            val seal = loadAndroidCanonicalTerminalSeal(
                                descriptor = descriptor,
                                coreSessionId = descriptor.conversationId,
                                execute = { applicationRuntime.executeQuery(it) },
                            ) ?: AndroidCanonicalRunTerminalSeal(
                                conversationId = descriptor.conversationId,
                                runId = descriptor.submissionId,
                                assistantMessageId = descriptor.assistantMessageId,
                                coreSessionId = descriptor.conversationId,
                                result = buildJsonObject {
                                    putJsonObject("value") {
                                        put("kind", if (ev.cancelled) "cancelled" else "answered")
                                        put("final_text", ev.finalText)
                                    }
                                },
                                resultDigest = "",
                                sealDigest = "",
                            )
                            terminalEmitted = true
                            emit(DeviceAgentCoordinatorEvent.Completed(seal))
                        }
                        is CoreAgentTurnEvent.TurnFailed -> {
                            if (ev.cancelled) {
                                throw CancellationException(ev.error)
                            }
                            throw IllegalStateException(ev.error)
                        }
                        else -> Unit
                    }
                }
                if (!terminalEmitted) {
                    val seal = loadAndroidCanonicalTerminalSeal(
                        descriptor = descriptor,
                        coreSessionId = descriptor.conversationId,
                        execute = { applicationRuntime.executeQuery(it) },
                    )
                    if (seal != null) {
                        emit(DeviceAgentCoordinatorEvent.Completed(seal))
                    }
                }
            } finally {
                interactionBridge.cancelAll()
                sessionRef.compareAndSet(session, null)
                session.close()
            }
        }
        return CoreTurnStartResult(
            sessionRef = sessionRef,
            cancelledFlag = cancelledFlag,
            interactionBridge = interactionBridge,
            events = events,
        )
    }

    private fun resolveCapability(toolName: String, toolPlan: AgentCoreAndroidToolPlan): String {
        for (raw in toolPlan.tools) {
            val obj = raw as? JsonObject ?: continue
            val fn = (obj["function"] as? JsonObject) ?: obj
            if (fn["name"]?.jsonPrimitive?.contentOrNull == toolName) {
                return obj["capability"]?.jsonPrimitive?.contentOrNull.orEmpty()
            }
        }
        return ""
    }

    private suspend fun handleLocalModelRequest(
        session: CoreAgentTurnSession,
        ev: CoreAgentTurnEvent.LocalModelRequest,
        localClient: LlmClient?,
    ) {
        if (localClient == null) {
            session.respond(
                buildJsonObject {
                    put("request_id", ev.requestId)
                    put("kind", "error")
                    put("error", "On-device local model client is unavailable")
                },
            )
            return
        }
        val sysPrompt = ev.payload["system_prompt"]?.jsonPrimitive?.contentOrNull.orEmpty()
        val rawMsgs = (ev.payload["messages"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }
        val simpleMsgs = rawMsgs.mapNotNull { msg ->
            val role = msg["role"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            val content = msg["content"]?.let { el ->
                (el as? JsonPrimitive)?.contentOrNull ?: el.toString()
            }.orEmpty()
            mapOf("role" to role, "content" to content)
        }
        val tools = (ev.payload["tools"] as? JsonArray)?.toList().orEmpty()
        val lastUser = simpleMsgs.lastOrNull { it["role"] == "user" }?.get("content").orEmpty()
        try {
            val input = ModelInput(
                messages = simpleMsgs,
                systemPrompt = sysPrompt.takeIf { it.isNotBlank() },
                userPrefs = buildMap {
                    if (lastUser.isNotBlank()) put("message", lastUser)
                    if (sysPrompt.isNotBlank()) put("custom_system_prompt", sysPrompt)
                },
                canonicalMessages = rawMsgs,
                tools = tools,
            )
            val out = localClient.generateSummary(input, timeout = null)
            session.respond(
                buildJsonObject {
                    put("request_id", ev.requestId)
                    put("kind", "completed")
                    put("content", out.text)
                    put("reasoning", out.reasoning)
                    put("stop_reason", out.finishReason)
                },
            )
        } catch (err: CancellationException) {
            session.respond(
                buildJsonObject {
                    put("request_id", ev.requestId)
                    put("kind", "error")
                    put("cancelled", true)
                    put("error", err.message ?: "Local model cancelled")
                },
            )
            throw err
        } catch (err: Throwable) {
            session.respond(
                buildJsonObject {
                    put("request_id", ev.requestId)
                    put("kind", "error")
                    put("cancelled", false)
                    put("error", err.message ?: "Local model failed")
                },
            )
        }
    }
}

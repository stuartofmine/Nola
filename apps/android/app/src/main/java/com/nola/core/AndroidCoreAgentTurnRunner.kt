// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.core

import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.journalNumber
import com.nola.data.repository.coreModelName
import com.nola.domain.model.*
import com.nola.llm.LlmClient
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.*

internal class CoreTurnInteractionBridge {
    private val lock = Any()
    private val pending = LinkedHashMap<String, CompletableDeferred<AndroidAgentPermissionDecision>>()

    fun register(requestId: String) = synchronized(lock) { CompletableDeferred<AndroidAgentPermissionDecision>().also { pending[requestId] = it } }
    fun remove(requestId: String) { synchronized(lock) { pending.remove(requestId) } }
    fun resolve(decision: AndroidAgentPermissionDecision): Boolean = synchronized(lock) { pending.remove(decision.requestId) }?.complete(decision) ?: false
    fun cancelAll() {
        val drained = synchronized(lock) { pending.toList().also { pending.clear() } }
        drained.forEach { (id, d) -> d.complete(AndroidAgentPermissionDecision(id, AndroidAgentPermissionUserDecision.Deny)) }
    }
}

internal data class CoreTurnStartResult(
    val sessionRef: AtomicReference<CoreAgentTurnSession?>, val cancelledFlag: AtomicBoolean,
    val interactionBridge: CoreTurnInteractionBridge, val events: Flow<DeviceAgentCoordinatorEvent>,
)

internal object AndroidCoreAgentTurnRunner {
    // Core publishes each cumulative through cursor just before its native event.
    // Batch only already queued text notifications. A cursor with no lookahead
    // must be shown immediately, even if it turns out to be a text update.
    private fun CoreAgentTurnSession.displayEvents(): Flow<CoreAgentTurnEvent> = flow {
        coroutineScope {
            val pending = events().produceIn(this)
            for (first in pending) {
                var event: CoreAgentTurnEvent? = first
                var text: CoreAgentTurnEvent.JournalCommitted? = null
                while (event is CoreAgentTurnEvent.JournalCommitted) {
                    val following = pending.tryReceive().getOrNull()
                    if (following !is CoreAgentTurnEvent.TextDelta) {
                        text?.let { emit(it) }
                        text = null
                        emit(event)
                        event = following
                        break
                    }
                    if (text != null && !event.advances(text)) emit(text)
                    text = event
                    // The UI reads text only from the verified snapshot. Leave
                    // reasoning, resets, tools, approvals and completion in order.
                    do { event = pending.tryReceive().getOrNull() } while (event is CoreAgentTurnEvent.TextDelta)
                }
                text?.let { emit(it) }
                event?.let { emit(it) }
            }
        }
    }

    private fun CoreAgentTurnEvent.JournalCommitted.advances(previous: CoreAgentTurnEvent.JournalCommitted): Boolean {
        val before = previous.frame.obj("through") ?: return false
        val after = frame.obj("through") ?: return false
        return frame["source_host_id"] == previous.frame["source_host_id"] && frame["session_id"] == previous.frame["session_id"] &&
            after["identity"] == before.getValue("identity") && after.journalNumber("sequence") > before.journalNumber("sequence")
    }

    private val rustNativeTools = setOf("web_search", "web_fetch", "conversation_history", "conversation_recall", "memory_search", "memory_store", "memory_delete", "skill_invoke")

    fun buildRouteJson(model: AndroidTurnModelSnapshot, enableThinking: Boolean): JsonObject {
        val cfg = model.openAiConfig ?: return buildJsonObject {
            put("mode", "local_host"); put("model", model.model.id.ifBlank { "local-device" })
            put("context_window", model.parameters.maxContextTokens); put("max_output_tokens", model.parameters.maxCompletionTokens)
        }
        val protocol = when (cfg.wireProtocol) {
            ModelWireProtocol.Responses -> "openai_responses"; ModelWireProtocol.ChatCompletions -> "openai_chat"
            ModelWireProtocol.Anthropic -> "anthropic"; ModelWireProtocol.Gemini -> "gemini"
        }
        val effort = if (enableThinking && cfg.executionCapabilities.reasoning) cfg.reasoningSelection?.str("value") ?: "medium" else null
        return buildJsonObject {
            put("protocol", protocol); put("endpoint", cfg.chatGptPlan?.account ?: cfg.baseUrl); put("model", cfg.model)
            if (cfg.chatGptPlan == null) put("api_key", cfg.apiKey)
            put("max_output_tokens", cfg.maxCompletionTokens); put("context_window", model.parameters.maxContextTokens)
            if (cfg.executionCapabilities.samplingParameters) {
                put("temperature", cfg.temperature.toDouble()); put("top_p", cfg.topP.toDouble()); cfg.topK?.let { put("top_k", it) }
            }
            effort?.takeIf(String::isNotBlank)?.let { put("reasoning_effort", it) }
            putJsonObject("capabilities") {
                put("toolCalls", cfg.executionCapabilities.toolCalls); put("imageInput", cfg.executionCapabilities.imageInput)
                cfg.executionCapabilities.nativePdfInput?.let { put("nativePdfInput", it) }
                put("imageGeneration", cfg.executionCapabilities.imageGeneration); put("videoGeneration", cfg.executionCapabilities.videoGeneration)
                put("reasoning", cfg.executionCapabilities.reasoning)
                put("samplingParameters", cfg.executionCapabilities.samplingParameters)
                put("samplingRequiresNoReasoning", cfg.executionCapabilities.samplingRequiresNoReasoning)
                cfg.executionCapabilities.chatOutputTokenField.explicitKey?.let { put("chatOutputTokenField", it) }
                put("streamReasoning", true)
            }
        }
    }

    fun buildDeviceToolsJson(toolPlan: AgentCoreAndroidToolPlan): JsonArray = buildJsonArray {
        for (raw in toolPlan.tools) {
            val obj = raw as? JsonObject ?: continue
            val fn = obj.obj("function") ?: obj
            val name = fn.str("name")?.trim().orEmpty()
            if (name.isEmpty() || name in rustNativeTools || name in AndroidConversationDataTools.names) continue
            val effect = obj.str("effect") ?: "read"; val cap = obj.str("capability").orEmpty()
            val domain = if (cap in setOf("files_read", "files_write", "network")) cap else if (effect == "read") "system" else "process"
            add(buildJsonObject {
                put("name", name); put("description", fn.str("description").orEmpty())
                put("parameters", fn["parameters"] ?: obj["input_schema"] ?: buildJsonObject { put("type", "object"); putJsonObject("properties") {} })
                put("read_only", effect == "read"); put("domain", domain); put("tier", "core")
            })
        }
    }

    private fun composeEffectiveSystemPrompt(
        base: String, components: List<AgentCoreContextComponent>, refs: List<AgentCoreMessage>,
    ): String = buildString {
        if (base.isNotBlank()) append(base.trim())
        for (c in components) {
            val rendered = (c.content as? JsonPrimitive)?.contentOrNull ?: c.content.toString()
            if (rendered.isNotBlank()) {
                if (isNotEmpty()) append("\n\n")
                val header = c.source?.title?.takeIf { it.isNotBlank() } ?: c.kind
                if (header.isNotBlank()) append("[").append(header).append("]\n")
                append(rendered.trim())
            }
        }
        for (ref in refs) if (ref.content.isNotBlank()) { if (isNotEmpty()) append("\n\n"); append(ref.content.trim()) }
    }

    fun startTurn(
        permissionBroker: AndroidAgentPermissionBroker, dataTools: AndroidConversationDataTools,
        applicationRuntime: AndroidApplicationRuntime, hostExecutor: AndroidAgentHostExecutor,
        request: AndroidAgentTurnRequest, model: AndroidTurnModelSnapshot, systemPrompt: String, enableThinking: Boolean,
        turnContextComponents: List<AgentCoreContextComponent> = emptyList(), preparedReferences: List<AgentCoreMessage> = emptyList(),
        planMode: Boolean = false,
    ): CoreTurnStartResult {
        val d = request.canonicalTurn
        val sysPrompt = composeEffectiveSystemPrompt(systemPrompt, turnContextComponents, preparedReferences)
        val modelName = model.model.coreModelName()
        val reqJson = buildJsonObject {
            put("conversation_id", d.conversationId); put("run_id", d.submissionId)
            put("user_message_id", d.userMessageId); put("assistant_message_id", d.assistantMessageId); put("prompt", request.input)
            d.queuedMessageId?.let { put("queued_message_id", it) }
            request.goalInstruction?.let { put("goal_instruction", it) }
            d.userContentJson?.let { put("user_content_json", it) }
            // Core ties the scheduled run to this turn and records its result.
            d.automationLease?.let { put("automation_lease", it.toJson()) }
            if (sysPrompt.isNotBlank()) put("system_prompt", sysPrompt)
            // Keep the same upload order as the editor, paired Host and direct model requests.
            if (request.attachments.isNotEmpty()) put("attachments", request.attachments.coreAttachments())
            put("plan_mode", planMode); put("mobile_safe_builtins", true); put("publish_live_journal", true)
            put("persist_user_message", true)
            put("locale", java.util.Locale.getDefault().toLanguageTag())
            // An advertised device tool plan is not a request to change the Core conversation policy.
            d.automationSpec?.permissionProfile?.let {
                require(it == request.toolPlan.permissionMode.wireValue)
                put("permission_profile", it)
            }
            put("stream", true); put("route", buildRouteJson(model, enableThinking)); put("device_tools", buildDeviceToolsJson(request.toolPlan))
        }
        val sessionRef = AtomicReference<CoreAgentTurnSession?>(null)
        val cancelledFlag = AtomicBoolean(false)
        val bridge = CoreTurnInteractionBridge()
        val localClient: LlmClient? = if (model.openAiConfig == null) model.client else null

        val events = flow {
            if (cancelledFlag.get()) throw CancellationException("Turn cancelled before start")
            val scoped = dataTools.schemas(
                d.conversationId, modelName, enabled = request.resultEgressAuthorized && model.model.executionCapabilities.toolCalls,
                automation = d.automationSpec,
            )
            val advertised = AndroidConversationDataTools.advertisedSources(scoped)
            val tools = (reqJson.getValue("device_tools") as JsonArray) + scoped
            val session = applicationRuntime.startAgentTurn(JsonObject(reqJson + ("device_tools" to JsonArray(tools))))
            sessionRef.set(session)
            if (cancelledFlag.get()) session.cancel()
            try {
                var terminalEmitted = false
                val stream = if (request.inputOrigin == DeviceAgentInputOrigin.INTERACTIVE_USER) session.displayEvents() else session.events()
                stream.collect { ev ->
                    when (ev) {
                        is CoreAgentTurnEvent.UserMessageCommitted -> {
                            // The pump handle exists before Core validates the queued head.
                            require(ev.conversationId == d.conversationId && ev.messageId == d.userMessageId)
                            emit(DeviceAgentCoordinatorEvent.Admitted(d.conversationId, d.submissionId))
                        }
                        is CoreAgentTurnEvent.ModelRetry -> emit(DeviceAgentCoordinatorEvent.ModelRetry(ev.message))
                        is CoreAgentTurnEvent.JournalCommitted -> ev.frame.obj("through")?.let { emit(DeviceAgentCoordinatorEvent.JournalPublications(listOf(it))) }
                        is CoreAgentTurnEvent.DeviceToolRequest -> {
                            if (cancelledFlag.get()) return@collect
                            if (ev.toolName in AndroidConversationDataTools.names) {
                                require(ev.requestId.isNotBlank() && ev.readOnly && ev.conversationId == d.conversationId &&
                                    ev.runId == d.submissionId)
                                val r = dataTools.call(d.conversationId, modelName, ev.toolName, ev.arguments,
                                    advertised = advertised[ev.toolName].orEmpty()) {
                                    !cancelledFlag.get() && (ev.expiresAtMs ?: 0L) > System.currentTimeMillis()
                                }
                                if (!cancelledFlag.get()) {
                                    session.respondDeviceTool(ev.requestId, r.output, r.error, r.code, r.summary, ev.conversationId, ev.runId)
                                }
                                return@collect
                            }
                            val res = hostExecutor.execute(AndroidAgentHostCallRequest(ev.requestId, ev.toolName, resolveCapability(ev.toolName, request.toolPlan), ev.arguments, null), request.toolPlan)
                            session.respondDeviceTool(ev.requestId, res.output, res.isError)
                        }
                        is CoreAgentTurnEvent.LocalModelRequest -> if (!cancelledFlag.get()) handleLocalModelRequest(session, ev, localClient)
                        is CoreAgentTurnEvent.ApprovalRequest -> {
                            check((ev.conversationId == null || ev.conversationId == d.conversationId) && (ev.runId == null || ev.runId == d.submissionId)) { permissionBroker.inactiveApprovalMessage }
                            val permReq = AndroidAgentPermissionRequest(
                                allowConversation = ev.allowSessionGrant, requestId = ev.requestId, callId = ev.requestId, toolName = ev.tool,
                                capability = "none", authorization = "none", rationale = ev.reason.ifBlank { ev.tool },
                                scope = ev.arguments?.toString(), targetPreview = ev.targetPreview, allowsInstruction = false,
                            )
                            val deferred = bridge.register(ev.requestId)
                            val decision = try {
                                // The stop can precede this event's registration on the UI thread.
                                if (cancelledFlag.get()) return@collect
                                permissionBroker.bindCoreConfirmation(permReq); emit(DeviceAgentCoordinatorEvent.PermissionRequested(permReq))
                                withTimeoutOrNull((ev.expiresAtMs - System.currentTimeMillis()).coerceAtMost(300_000L)) { deferred.await() }
                            } finally { permissionBroker.clearPermissionRequest(ev.requestId); bridge.remove(ev.requestId) }
                            if (cancelledFlag.get()) return@collect
                            val accepted = session.respondApproval(ev.requestId, d.conversationId, decision?.decision ?: AndroidAgentPermissionUserDecision.Deny)
                            check(accepted || cancelledFlag.get()) { permissionBroker.inactiveApprovalMessage }
                        }
                        is CoreAgentTurnEvent.UserQuestion -> {
                            val deferred = bridge.register(ev.requestId)
                            val decision = try {
                                if (cancelledFlag.get()) return@collect
                                emit(DeviceAgentCoordinatorEvent.PermissionRequested(AndroidAgentPermissionRequest(
                                    allowConversation = false, requestId = ev.requestId, callId = ev.requestId, toolName = "request_user_input",
                                    capability = "user_question", authorization = "confirm", rationale = ev.question, scope = null,
                                    questionOptions = ev.options, allowsInstruction = true, originKind = "user_question",
                                )))
                                deferred.await()
                            } finally { bridge.remove(ev.requestId) }
                            if (cancelledFlag.get()) return@collect
                            val answer = decision.instruction?.takeIf { decision.decision == AndroidAgentPermissionUserDecision.ProvideInstruction && it.isNotBlank() }
                            check(session.respondUserQuestion(ev.requestId, answer, cancelled = answer == null) || cancelledFlag.get()) { permissionBroker.inactiveApprovalMessage }
                        }
                        is CoreAgentTurnEvent.TurnCompleted -> {
                            val seal = loadAndroidCanonicalTerminalSeal(d, d.conversationId, applicationRuntime::executeQuery) ?: d.withoutSeal(when (ev.status) {
                                "cancelled" -> "cancelled"
                                "failed" -> "failed"
                                "completed", null -> "answered"
                                else -> "incomplete"
                            }, ev.finalText)
                            terminalEmitted = true
                            emit(DeviceAgentCoordinatorEvent.Completed(seal, ev.status))
                        }
                        is CoreAgentTurnEvent.TurnFailed -> {
                            if (!ev.cancelled && d.queuedMessageId != null && ev.code == "queued_message_stale") {
                                throw AndroidApplicationRuntime.RejectedMutation(ev.error, ev.code)
                            }
                            if (!ev.cancelled) throw IllegalStateException(ev.error)
                            // Core may publish an explicit cancellation as turn_failed after
                            // committing the terminal journal. Preserve that final projection.
                            val seal = loadAndroidCanonicalTerminalSeal(d, d.conversationId, applicationRuntime::executeQuery)
                                ?: throw CancellationException(ev.error)
                            terminalEmitted = true
                            emit(DeviceAgentCoordinatorEvent.Completed(seal, "cancelled"))
                        }
                        else -> Unit
                    }
                }
                if (!terminalEmitted) loadAndroidCanonicalTerminalSeal(d, d.conversationId, applicationRuntime::executeQuery)?.let { emit(DeviceAgentCoordinatorEvent.Completed(it)) }
            } finally { bridge.cancelAll(); sessionRef.compareAndSet(session, null); session.close() }
        }
        return CoreTurnStartResult(sessionRef, cancelledFlag, bridge, events)
    }

    private fun resolveCapability(toolName: String, toolPlan: AgentCoreAndroidToolPlan): String =
        toolPlan.tools.asSequence().mapNotNull { it as? JsonObject }.firstOrNull { (it.obj("function") ?: it).str("name") == toolName }?.str("capability").orEmpty()

    private fun localModelError(requestId: String, error: String, cancelled: Boolean? = null) = buildJsonObject {
        put("request_id", requestId); put("kind", "error"); cancelled?.let { put("cancelled", it) }; put("error", error)
    }

    private suspend fun handleLocalModelRequest(session: CoreAgentTurnSession, ev: CoreAgentTurnEvent.LocalModelRequest, localClient: LlmClient?) {
        if (localClient == null) { session.respond(localModelError(ev.requestId, "On-device local model client is unavailable")); return }
        val sysPrompt = ev.payload.str("system_prompt").orEmpty()
        val rawMsgs = ev.payload.arr("messages").orEmpty().mapNotNull { it as? JsonObject }
        val simpleMsgs = rawMsgs.mapNotNull { m ->
            val role = m.str("role") ?: return@mapNotNull null
            mapOf("role" to role, "content" to (m["content"]?.let { (it as? JsonPrimitive)?.contentOrNull ?: it.toString() }.orEmpty()))
        }
        val lastUser = simpleMsgs.lastOrNull { it["role"] == "user" }?.get("content").orEmpty()
        try {
            val out = localClient.generateSummary(ModelInput(
                messages = simpleMsgs, systemPrompt = sysPrompt.takeIf { it.isNotBlank() },
                userPrefs = buildMap { if (lastUser.isNotBlank()) put("message", lastUser); if (sysPrompt.isNotBlank()) put("custom_system_prompt", sysPrompt) },
                canonicalMessages = rawMsgs, tools = ev.payload.arr("tools")?.toList().orEmpty(),
            ), timeout = null)
            session.respond(buildJsonObject {
                put("request_id", ev.requestId); put("kind", "completed"); put("content", out.text); put("reasoning", out.reasoning); put("stop_reason", out.finishReason)
            })
        } catch (err: CancellationException) {
            session.respond(localModelError(ev.requestId, err.message ?: "Local model cancelled", true)); throw err
        } catch (err: Throwable) {
            session.respond(localModelError(ev.requestId, err.message ?: "Local model failed", false))
        }
    }
}

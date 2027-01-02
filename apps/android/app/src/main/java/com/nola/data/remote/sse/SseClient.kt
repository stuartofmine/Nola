package com.nola.data.remote.sse

import com.nola.agent.trace.AgentTraceEvent
import com.nola.core.*
import com.nola.data.remote.applyStreamingTimeouts
import com.nola.data.remote.mobile_crypto.EncryptedEnvelope
import com.nola.data.remote.mobile_crypto.MobileCrypto
import com.nola.data.repository.ConversationProgressItem
import com.nola.util.DiagnosticLog as Log
import io.ktor.client.HttpClient
import io.ktor.client.request.*
import io.ktor.client.statement.HttpResponse
import io.ktor.client.statement.bodyAsChannel
import io.ktor.http.ContentType
import io.ktor.http.content.TextContent
import io.ktor.utils.io.readUTF8Line
import java.net.URI
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.*

sealed class SseEvent {
    data class SubmissionReceipt(val receipt: JsonObject) : SseEvent()
    data class CoreProjectionHint(val conversationId: String, val type: String) : SseEvent()
    data class ContextUsageChanged(val envelope: JsonObject) : SseEvent()
    data class AssistantJournal(val envelope: JsonObject) : SseEvent()
    data class AssistantTerminal(val envelope: JsonObject) : SseEvent()
    data class Trace(val event: AgentTraceEvent) : SseEvent()
    data class TurnLifecycle(val envelope: JsonObject) : SseEvent()
    data class TaskProjection(val conversationId: String, val cursor: Long, val projection: AgentCoreTaskProjection?, val planRows: List<ConversationProgressItem>? = null) : SseEvent()
    data class TaskStreamCheckpoint(val conversationId: String, val cursor: Long, val removed: Boolean = false) : SseEvent()
    data class PermissionRequest(
        val allowConversation: Boolean, val id: String, val toolName: String, val args: Map<String, String>,
        val match: String, val reason: String, val permissionInstructions: List<AgentPermissionInstruction> = emptyList(),
        val message: String, val nonce: String? = null, val hostId: String? = null, val clientId: String? = null,
        val sessionId: String? = null, val taskId: String? = null, val expiresAt: Long? = null,
        val protocolVersion: Int? = null, val safeReviewText: String? = null, val supportsIntervention: Boolean = false,
        val suggestedPrefix: String? = null,
    ) : SseEvent()
    data class DeviceToolRequest(
        val id: String, val nonce: String, val hostId: String, val clientId: String, val sessionId: String,
        val toolName: String, val capability: String, val arguments: JsonObject, val args: Map<String, String>,
        val expiresAt: Long, val protocolVersion: Int,
        val runId: String? = null, val readOnly: Boolean = false,
        /** What is asked, in the words of Core. An earlier computer sends only the arguments. */
        val targetPreview: String? = null,
    ) : SseEvent() {
        fun expired(): Boolean {
            // Core sends epoch milliseconds. Older bridges used epoch seconds.
            val now = System.currentTimeMillis()
            return expiresAt <= if (expiresAt < 10_000_000_000L) now / 1_000L else now
        }
    }
    sealed class V2 : SseEvent()
    data class V2SessionStarted(val sessionId: String, val model: String = "") : V2()
    data class V2TextDelta(val delta: String) : V2()
    data class V2ReasoningDelta(val delta: String) : V2()
    sealed class V2Tool : V2() { abstract val callId: String; abstract val name: String }
    data class V2ToolStarted(
        override val callId: String, override val name: String, val arguments: JsonElement? = null,
    ) : V2Tool()
    data class V2ToolFinished(
        override val callId: String, override val name: String, val isError: Boolean, val summary: String,
        val cancelled: Boolean = false, val fullOutputRef: String? = null,
    ) : V2Tool()
    data class V2Compacted(val summary: String?, val tokensBefore: String?, val tokensAfter: String?) : V2()
    data class V2UiSurface(val snapshot: JsonObject) : V2()
    data class V2PermissionRequested(
        val requestId: String, val tool: String, val reason: String, val arguments: JsonElement? = null,
        val safeReviewText: String? = null, val supportsIntervention: Boolean = false,
        val allowSessionGrant: Boolean = false, val suggestedPrefix: String? = null,
        val riskLevel: String? = null, val targetPreview: String? = null,
    ) : V2()
    data class V2PermissionResolved(val requestId: String) : V2()
    data class V2UserQuestion(val requestId: String, val question: String, val options: List<String> = emptyList()) : V2()
    data class V2UserQuestionResolved(val requestId: String) : V2()
    data class V2ExpertReply(val roomId: String = "", val expertId: String = "", val expertName: String = "", val role: String = "", val content: String = "") : V2()
    /** The model did not answer and is asked again. */
    data class V2ModelRetry(val message: String) : V2()
    data object V2StreamReset : V2()
    data class V2TaskSnapshot(val conversationId: String, val cursor: Long = 0L, val payload: JsonObject = JsonObject(emptyMap())) : V2()
    data class V2TaskEvent(val conversationId: String, val seq: Long = 0L, val kind: String = "", val payload: JsonObject = JsonObject(emptyMap())) : V2()
    data class V2TurnCompleted(
        val sessionId: String, val finalText: String, val cancelled: Boolean = false, val status: String? = null,
        val replyProgress: com.nola.domain.model.ReplyProgress? = null,
    ) : V2()
    data class Error(val message: String, val code: String? = null) : SseEvent()
}

class SseStatusException(val statusCode: Int, message: String = "SSE request failed ($statusCode)") : IllegalStateException(message)

private val TURN_LIFECYCLE_TYPES = setOf("turn_started", "turn_completed", "turn_failed", "turn_cancelled")
private val CORE_PROJECTION_HINT_PAYLOADS = mapOf(
    "core_task_updated" to "task", "core_skill_runtime_updated" to "update", "core_capabilities_activated" to "capability_ids",
    "core_permission_projection_updated" to "permission_projection", "core_memory_runtime_projection_updated" to "memory_runtime_projection",
)

@Singleton
class SseClient @Inject constructor(private val httpClient: HttpClient) {
    fun stream(url: String, bodyJson: String, headers: Map<String, String>, mobileCryptoToken: String? = null, requestClient: HttpClient = httpClient): Flow<SseEvent> =
        streamInternal("POST", url, bodyJson, headers, mobileCryptoToken, requestClient)

    fun streamGet(url: String, headers: Map<String, String>, mobileCryptoToken: String? = null, requestClient: HttpClient = httpClient): Flow<SseEvent> =
        streamInternal("GET", url, null, headers, mobileCryptoToken, requestClient)

    private fun streamInternal(
        method: String, url: String, bodyJson: String?, headers: Map<String, String>, mobileCryptoToken: String?, requestClient: HttpClient,
    ): Flow<SseEvent> = flow {
        val requiresCustomTransport = runCatching {
            val uri = URI(url); val scheme = uri.scheme?.lowercase(); val host = uri.host?.lowercase().orEmpty()
            (scheme != "http" && scheme != "https") || host.endsWith(".ts.net") || host.endsWith(".tailcat.internal")
        }.getOrDefault(false)
        if (requestClient === httpClient && !requiresCustomTransport && CoreRemoteHostClient.isAvailable) {
            val coreHeaders = if (bodyJson != null && headers.keys.none { it.equals("Content-Type", true) }) headers + ("Content-Type" to "application/json") else headers
            CoreRemoteHostClient.streamSse(baseUrl = url, path = "", method = method, headers = coreHeaders, body = bodyJson?.let(::JsonPrimitive)).collect { ev ->
                when (ev) {
                    is CoreRemoteSseEvent.Frame -> {
                        val payload = ev.rawData.trim()
                        if (payload.isNotEmpty() && payload != "[DONE]") decodeAndEmit(payload, mobileCryptoToken, "Core SSE") { emit(it) }
                    }
                    is CoreRemoteSseEvent.Error -> {
                        val detail = ev.canonicalError?.userMessage?.takeIf { it.isNotBlank() }
                            ?: ev.message.takeIf { it.isNotBlank() }
                        throw if (ev.status > 0) SseStatusException(ev.status, detail ?: "SSE request failed (${ev.status})")
                        else IllegalStateException(detail ?: "SSE stream failed")
                    }
                    else -> Unit
                }
            }
            return@flow
        }
        val statement = if (bodyJson != null) {
            requestClient.preparePost(url) {
                headers.forEach { (k, v) -> if (!k.equals("Content-Type", true)) this.headers.append(k, v) }
                setBody(TextContent(bodyJson, ContentType.Application.Json)); applyStreamingTimeouts(requestClient)
            }
        } else {
            requestClient.prepareGet(url) { headers.forEach { (k, v) -> this.headers.append(k, v) }; applyStreamingTimeouts(requestClient) }
        }
        statement.execute { response -> collectSseResponse(response, mobileCryptoToken) { emit(it) } }
    }.flowOn(Dispatchers.IO)

    private suspend fun decodeAndEmit(payload: String, mobileCryptoToken: String?, label: String, emitEvent: suspend (SseEvent) -> Unit) {
        try { decodeSsePayload(payload, mobileCryptoToken, NolaJson.Lenient)?.let { emitEvent(it) } }
        catch (e: CancellationException) { throw e }
        catch (e: IllegalStateException) { throw e }
        catch (_: Exception) { runCatching { Log.w("SseClient", "Skipping undecodable $label frame") } }
    }

    private suspend fun collectSseResponse(response: HttpResponse, mobileCryptoToken: String?, emitEvent: suspend (SseEvent) -> Unit) {
        if (response.status.value !in 200..299) throw SseStatusException(response.status.value)
        val channel = response.bodyAsChannel()
        var frame = StringBuilder()
        var hasData = false
        var frameBytes = 0
        suspend fun flushFrame(): Boolean {
            if (!hasData) return false
            val payload = frame.toString().trim()
            if (frame.capacity() > 64 * 1024) frame = StringBuilder() else frame.clear()
            hasData = false
            frameBytes = 0
            if (payload.isEmpty()) return false
            if (payload == "[DONE]") return true
            decodeAndEmit(payload, mobileCryptoToken, "SSE", emitEvent)
            return false
        }
        var first = true
        while (!channel.isClosedForRead) {
            val raw = channel.readUTF8Line(MAX_SSE_BYTES) ?: break
            val line = if (first) raw.removePrefix("\uFEFF") else raw
            first = false
            if (line.isEmpty()) {
                if (flushFrame()) return
                continue
            }
            val value = sseDataLineValue(line) ?: continue
            frameBytes += value.toByteArray(Charsets.UTF_8).size + if (hasData) 1 else 0
            if (frameBytes > MAX_SSE_BYTES) throw SseStatusException(413)
            if (hasData) frame.append('\n')
            frame.append(value)
            hasData = true
        }
        if (hasData) flushFrame()
    }
}

// Matches nola_llm::MAX_SSE_LINE_BYTES for non-Core transports.
private const val MAX_SSE_BYTES = 16 * 1024 * 1024

internal fun sseDataLineValue(line: String): String? =
    if (!line.startsWith("data:")) null else line.substringAfter("data:").let { if (it.startsWith(" ")) it.drop(1) else it }

internal fun decodeSsePayload(payload: String, mobileCryptoToken: String?, json: Json = NolaJson.Lenient): SseEvent? {
    if (payload == "[DONE]") return null
    val raw = runCatching { json.parseToJsonElement(payload) as? JsonObject }.getOrNull()?.takeIf { it.isNotEmpty() } ?: return null
    val isEncrypted = raw.str("type") == "encrypted"
    val event = if (isEncrypted) {
        val token = mobileCryptoToken ?: throw IllegalStateException("Encrypted SSE event requires a mobile bridge token")
        try { MobileCrypto.decryptJsonObject(json.decodeFromJsonElement<EncryptedEnvelope>(raw), token) }
        catch (e: Exception) { throw IllegalStateException("Failed to decrypt Web host SSE event", e) }
    } else raw
    if (event.isEmpty()) return null
    decodeV2AgentEvent(event)?.let { return it }
    val source = if (isEncrypted) "Web host" else "Agent Host"
    try { require(event.obj("trace")?.obj("payload")?.containsKey("delta") != true) { "Trace cannot carry assistant or tool body deltas" } }
    catch (e: Exception) { throw IllegalStateException("Failed to decode $source SSE event", e) }
    decodeCoreProjectionHint(event)?.let { return it }
    return try { decodeLegacyHostEvent(event, json) } catch (_: Exception) { runCatching { Log.w("SseClient", "Skipping unknown $source SSE event") }; null }
}

private fun JsonElement.asPreviewString(): String = (this as? JsonPrimitive)?.contentOrNull ?: toString()

private fun decodeLegacyHostEvent(e: JsonObject, json: Json): SseEvent {
    val type = e.str("type")
    when (type) {
        "context_usage" -> return SseEvent.ContextUsageChanged(e)
        "submission_receipt" -> return SseEvent.SubmissionReceipt(e.getValue("receipt") as? JsonObject ?: error("Invalid submission receipt"))
        "assistant_journal_committed_v1" -> return SseEvent.AssistantJournal(e)
        "assistant_run_terminal_committed_v1" -> return SseEvent.AssistantTerminal(e)
    }
    if (type != "permission_request" && type != "device_tool_request") e.obj("trace")?.let { return SseEvent.Trace(json.decodeFromJsonElement<AgentTraceEvent>(it)) }
    if (type in TURN_LIFECYCLE_TYPES) return SseEvent.TurnLifecycle(e)
    return when (type) {
        "permission_request" -> SseEvent.PermissionRequest(
            allowConversation = requireNotNull(e.bool("allow_conversation")) { "Missing permission scope eligibility" },
            id = e.str("id").orEmpty(), toolName = e.str("tool_name") ?: e.str("name") ?: "unknown",
            args = e.obj("args")?.mapValues { it.value.asPreviewString() } ?: emptyMap(),
            match = e.str("match").orEmpty(), reason = e.str("reason").orEmpty(),
            permissionInstructions = e.arr("permission_instructions")?.let { json.decodeFromJsonElement<List<AgentPermissionInstruction>>(it) } ?: emptyList(),
            message = e.str("message").orEmpty(), supportsIntervention = e.bool("supports_intervention") ?: false,
            safeReviewText = e.str("safe_review_text")?.also { require(it.toByteArray(Charsets.UTF_8).size <= 32 * 1024) { "Host permission review exceeds limit" } },
            nonce = e.str("nonce"), hostId = e.str("host_id"), clientId = e.str("client_id"), sessionId = e.str("session_id"),
            taskId = e.str("task_id")?.takeIf { it.isNotBlank() }, expiresAt = e.long("expires_at"), protocolVersion = e.int("protocol_version"),
            suggestedPrefix = e.str("suggested_prefix")?.trim()?.takeIf { it.isNotEmpty() },
        )
        "device_tool_request" -> {
            val arguments = e.obj("arguments") ?: e.obj("args")
            val capability = e.str("capability") ?: "none"
            val id = e.str("request_id") ?: e.str("id").orEmpty()
            if (capability == AndroidConversationDataTools.CAPABILITY) {
                requireNotNull(arguments)
                require(listOf("arguments", "args").all { it !in e || e[it] == arguments })
                require("id" !in e || e.str("id") == id)
            }
            val parameters = arguments ?: JsonObject(emptyMap())
            SseEvent.DeviceToolRequest(
                id = id, nonce = e.str("nonce").orEmpty(),
                hostId = e.str("host_id").orEmpty(), clientId = e.str("client_id").orEmpty(),
                sessionId = e.str("session_id") ?: e.str("conversationId") ?: e.str("conversation_id") ?: "",
                toolName = e.str("tool_name") ?: e.str("name") ?: "unknown", capability = capability,
                arguments = parameters, args = parameters.mapValues { it.value.asPreviewString() },
                expiresAt = e.long("expires_at_ms") ?: e.long("expires_at") ?: 0L, protocolVersion = e.int("protocol_version") ?: 0,
                runId = e.str("run_id"), readOnly = e["read_only"] == JsonPrimitive(true),
                targetPreview = e.str("target_preview")?.trim()?.takeIf { it.isNotEmpty() },
            )
        }
        "task_stream_checkpoint" -> SseEvent.TaskStreamCheckpoint(e.str("conversationId") ?: e.str("conversation_id") ?: "", (e.long("cursor") ?: 0L).coerceAtLeast(0L))
        "error", "submission_rejected" -> SseEvent.Error(
            e.obj("error_detail")?.str("user_message")?.takeIf { it.isNotBlank() }
                ?: e.str("message")?.takeIf { it.isNotBlank() }
                ?: e.str("error")?.takeIf { it.isNotBlank() }
                ?: e.str("text")?.takeIf { it.isNotBlank() }
                ?: "Unknown error",
            if (type == "submission_rejected") e.str("reason_code") else e.obj("error_detail")?.str("code") ?: e.str("code"),
        )
        else -> throw IllegalArgumentException("Unsupported Agent Host event type: $type")
    }
}

internal fun decodeHostTaskFrame(owner: String, cursor: Long, value: JsonElement?): SseEvent.TaskProjection {
    val obj = value as? JsonObject; val rows = obj?.arr("tasks"); val format = obj?.str("format")
    if (format != null) check(format == "task_list_v1" && rows != null) { "Unsupported Host task list format" }
    val isList = rows != null && (format == "task_list_v1" || ("order" !in obj && rows.all { r ->
        val item = r as? JsonObject; item != null && "title" in item && "status" in item && "owner_turn_id" !in item
    }))
    val plan = if (isList) {
        check(obj?.str("session_id") == owner && owner.isNotEmpty() && cursor >= 0) { "Host task list owner or cursor mismatch" }
        rows.orEmpty().mapNotNull { r ->
            val item = r as? JsonObject ?: return@mapNotNull null
            if (item.str("kind") != "todo") return@mapNotNull null
            ConversationProgressItem(item.getValue("id").jsonPrimitive.content, item.getValue("title").jsonPrimitive.content, item.getValue("status").jsonPrimitive.content)
        }
    } else null
    return SseEvent.TaskProjection(owner, cursor, decodeAgentCoreTaskProjection(value, owner), plan)
}

private fun decodeV2AgentEvent(e: JsonObject): SseEvent? {
    val type = e.str("type") ?: return null
    val convId = { e.str("conversation_id") ?: e.str("conversationId") ?: "" }
    return when (type) {
        "session_started" -> SseEvent.V2SessionStarted(e.str("session_id").orEmpty(), e.str("model").orEmpty())
        "text_delta" -> SseEvent.V2TextDelta(e.str("delta").orEmpty())
        "reasoning_delta" -> SseEvent.V2ReasoningDelta(e.str("delta").orEmpty())
        "tool_started" -> SseEvent.V2ToolStarted(e.str("call_id").orEmpty(), e.str("name").orEmpty(), e["arguments"])
        "tool_finished" -> SseEvent.V2ToolFinished(
            e.str("call_id").orEmpty(), e.str("name").orEmpty(), e.str("is_error") == "true",
            e.str("summary").orEmpty(), cancelled = e["cancelled"] == JsonPrimitive(true), fullOutputRef = e.str("full_output_ref"),
        )
        "compacted" -> SseEvent.V2Compacted(e.str("summary"), e.str("tokens_before"), e.str("tokens_after"))
        "ui_surface" -> e.obj("snapshot")?.let(SseEvent::V2UiSurface)
        "permission_requested" -> SseEvent.V2PermissionRequested(
            e.str("request_id").orEmpty(), e.str("tool").orEmpty(), e.str("reason").orEmpty(), e["arguments"],
            e.str("safe_review_text"), e.bool("supports_intervention") ?: false,
            e.bool("allow_session_grant") ?: (e.str("allow_session_grant") == "true"),
            e.str("suggested_prefix")?.trim()?.takeIf { it.isNotEmpty() },
            e.str("risk_level")?.trim()?.takeIf { it.isNotEmpty() },
            e.str("target_preview")?.trim()?.takeIf { it.isNotEmpty() },
        )
        "permission_resolved" -> SseEvent.V2PermissionResolved(e.str("request_id").orEmpty())
        "user_question" -> SseEvent.V2UserQuestion(e.str("request_id").orEmpty(), e.str("question").orEmpty(), e.arr("options")?.mapNotNull { (it as? JsonPrimitive)?.contentOrNull } ?: emptyList())
        "user_question_resolved" -> SseEvent.V2UserQuestionResolved(e.str("request_id").orEmpty())
        "stream_reset" -> SseEvent.V2StreamReset
        "status_notice" -> e.str("message")?.takeIf { it.isNotBlank() }?.let(SseEvent::V2ModelRetry)
        "expert_reply" -> SseEvent.V2ExpertReply(e.str("room_id").orEmpty(), e.str("expert_id").orEmpty(), e.str("expert_name").orEmpty(), e.str("role").orEmpty(), e.str("content").orEmpty())
        "task_snapshot" -> SseEvent.V2TaskSnapshot(convId(), (e.long("cursor") ?: 0L).coerceAtLeast(0L), e)
        "task_event" -> SseEvent.V2TaskEvent(convId(), (e.long("seq") ?: e.str("id")?.toLongOrNull() ?: 0L).coerceAtLeast(0L), e.str("kind").orEmpty(), e.obj("payload") ?: e)
        "task_projection" -> decodeHostTaskFrame(e.str("conversationId") ?: e.str("conversation_id") ?: "", e.long("cursor") ?: 0L, e["taskProjection"] ?: e["task_projection"])
        "conversation_removed" -> SseEvent.TaskStreamCheckpoint(e.str("conversationId").orEmpty(), e.long("cursor") ?: 0L, removed = true)
        "turn_completed" -> {
            val status = e.coreTurnStatus()
            SseEvent.V2TurnCompleted(e.str("session_id").orEmpty(), e.str("final_text").orEmpty(),
                cancelled = status == "cancelled", status = status,
                replyProgress = if (status == "completed") com.nola.domain.model.ReplyProgress.decode(e["reply_progress"]) else null)
        }
        else -> null
    }
}

private fun decodeCoreProjectionHint(e: JsonObject): SseEvent.CoreProjectionHint? {
    val type = e.str("type") ?: return null
    val payload = CORE_PROJECTION_HINT_PAYLOADS[type] ?: return null
    require(e.str("protocol_version") == "1")
    val conv = requireNotNull(e.str("session_id")).also { require(it.isNotBlank()) }
    if (type == "core_capabilities_activated") require(e[payload] is JsonArray) else require(e[payload] is JsonObject)
    return SseEvent.CoreProjectionHint(conv, type)
}

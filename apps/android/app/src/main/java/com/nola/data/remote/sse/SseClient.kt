package com.nola.data.remote.sse

import com.nola.util.DiagnosticLog as Log
import com.nola.agent.trace.AgentTraceEvent
import com.nola.core.AgentPermissionInstruction
import com.nola.core.CoreRemoteHostClient
import com.nola.core.CoreRemoteSseEvent
import com.nola.core.NolaJson
import com.nola.core.arr
import com.nola.core.bool
import com.nola.core.int
import com.nola.core.long
import com.nola.core.obj
import com.nola.core.str
import com.nola.data.remote.applyStreamingTimeouts
import com.nola.data.remote.mobile_crypto.EncryptedEnvelope
import com.nola.data.remote.mobile_crypto.MobileCrypto
import io.ktor.client.HttpClient
import io.ktor.client.request.prepareGet
import io.ktor.client.request.preparePost
import io.ktor.client.request.setBody
import io.ktor.client.statement.HttpResponse
import io.ktor.client.statement.bodyAsChannel
import io.ktor.http.ContentType
import io.ktor.http.content.TextContent
import io.ktor.utils.io.readUTF8Line
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonPrimitive

sealed class SseEvent {
    data class SubmissionReceipt(val receipt: JsonObject) : SseEvent()
    // Hints only: task subscriptions, permission challenges and journals remain authoritative.
    data class CoreProjectionHint(val conversationId: String, val type: String) : SseEvent()
    data class ContextUsageChanged(val envelope: JsonObject) : SseEvent()
    data class AssistantJournal(val envelope: JsonObject) : SseEvent()
    data class AssistantTerminal(val envelope: JsonObject) : SseEvent()
    data class Trace(val event: AgentTraceEvent) : SseEvent()
    data class TurnLifecycle(val envelope: JsonObject) : SseEvent()
    data class TaskProjection(
        val conversationId: String,
        val cursor: Long,
        val projection: com.nola.core.AgentCoreTaskProjection?,
        val planRows: List<com.nola.data.repository.ConversationProgressItem>? = null,
    ) : SseEvent()
    data class TaskStreamCheckpoint(
        val conversationId: String,
        val cursor: Long,
        val removed: Boolean = false,
    ) : SseEvent()
    data class PermissionRequest(
        val allowConversation: Boolean,
        val id: String,
        val toolName: String,
        val args: Map<String, String>,
        val match: String,
        val reason: String,
        val permissionInstructions: List<AgentPermissionInstruction> = emptyList(),
        val message: String,
        val nonce: String? = null,
        val hostId: String? = null,
        val clientId: String? = null,
        val sessionId: String? = null,
        val taskId: String? = null,
        val expiresAt: Long? = null,
        val protocolVersion: Int? = null,
        val safeReviewText: String? = null,
        val supportsIntervention: Boolean = false,
        val suggestedPrefix: String? = null,
    ) : SseEvent()
    data class DeviceToolRequest(
        val id: String,
        val nonce: String,
        val hostId: String,
        val clientId: String,
        val sessionId: String,
        val toolName: String,
        val capability: String,
        val arguments: JsonObject,
        val args: Map<String, String>,
        val expiresAt: Long,
        val protocolVersion: Int
    ) : SseEvent()
    data class ExternalSessionStarted(val backendId: String, val sessionId: String) : SseEvent()
    // Direct V2 streams can start before a journal submission receipt.
    sealed class V2 : SseEvent()
    data class V2SessionStarted(val sessionId: String, val model: String = "") : V2()
    data class V2TextDelta(val delta: String) : V2()
    data class V2ReasoningDelta(val delta: String) : V2()
    sealed class V2Tool : V2() {
        abstract val callId: String
        abstract val name: String
    }
    data class V2ToolStarted(
        override val callId: String,
        override val name: String,
    ) : V2Tool()
    data class V2ToolFinished(
        override val callId: String,
        override val name: String,
        val isError: Boolean,
        val summary: String,
    ) : V2Tool()
    data class V2Compacted(val summary: String) : V2()
    data class V2UiSurface(val snapshot: JsonObject) : V2()
    data class V2PermissionRequested(
        val requestId: String,
        val tool: String,
        val reason: String,
        val arguments: JsonElement? = null,
        val safeReviewText: String? = null,
        val supportsIntervention: Boolean = false,
        val allowSessionGrant: Boolean = false,
        val suggestedPrefix: String? = null,
    ) : V2()
    data class V2UserQuestion(
        val requestId: String,
        val question: String,
        val options: List<String> = emptyList(),
    ) : V2()
    data class V2ExpertReply(
        val roomId: String = "",
        val expertId: String = "",
        val expertName: String = "",
        val role: String = "",
        val content: String = "",
    ) : V2()
    data object V2StreamReset : V2()
    data class V2TaskSnapshot(
        val conversationId: String,
        val cursor: Long = 0L,
        val payload: JsonObject = JsonObject(emptyMap()),
    ) : V2()
    data class V2TaskEvent(
        val conversationId: String,
        val seq: Long = 0L,
        val kind: String = "",
        val payload: JsonObject = JsonObject(emptyMap()),
    ) : V2()
    data class V2TurnCompleted(val sessionId: String, val finalText: String) : V2()
    data class Error(val message: String, val code: String? = null) : SseEvent()
}

class SseStatusException(val statusCode: Int) : IllegalStateException("SSE request failed ($statusCode)")

@Singleton
class SseClient @Inject constructor(
    private val httpClient: HttpClient
) {
    fun stream(
        url: String,
        bodyJson: String,
        headers: Map<String, String>,
        mobileCryptoToken: String? = null,
        requestClient: HttpClient = httpClient
    ): Flow<SseEvent> = streamInternal("POST", url, bodyJson, headers, mobileCryptoToken, requestClient)

    fun streamGet(
        url: String,
        headers: Map<String, String>,
        mobileCryptoToken: String? = null,
        requestClient: HttpClient = httpClient
    ): Flow<SseEvent> = streamInternal("GET", url, null, headers, mobileCryptoToken, requestClient)

    private fun streamInternal(
        method: String,
        url: String,
        bodyJson: String?,
        headers: Map<String, String>,
        mobileCryptoToken: String?,
        requestClient: HttpClient,
    ): Flow<SseEvent> = flow {
        val requiresTailcatOrCustomTransport = runCatching {
            val uri = java.net.URI(url)
            val scheme = uri.scheme?.lowercase()
            val host = uri.host?.lowercase().orEmpty()
            (scheme != "http" && scheme != "https") ||
                host.endsWith(".ts.net") ||
                host.endsWith(".tailcat.internal")
        }.getOrDefault(false)
        if (requestClient === httpClient && !requiresTailcatOrCustomTransport && CoreRemoteHostClient.isAvailable) {
            val coreHeaders = if (bodyJson != null && headers.keys.none { it.equals("Content-Type", ignoreCase = true) }) {
                headers + ("Content-Type" to "application/json")
            } else {
                headers
            }
            CoreRemoteHostClient.streamSse(
                baseUrl = url,
                path = "",
                method = method,
                headers = coreHeaders,
                body = bodyJson?.let(::JsonPrimitive),
            ).collect { ev ->
                when (ev) {
                    is CoreRemoteSseEvent.Frame -> {
                        val payload = ev.rawData.trim()
                        if (payload.isEmpty() || payload == "[DONE]") return@collect
                        decodeAndEmit(payload, mobileCryptoToken, "Core SSE") { emit(it) }
                    }
                    is CoreRemoteSseEvent.Error -> {
                        if (ev.status > 0) throw SseStatusException(ev.status)
                        throw IllegalStateException(ev.message)
                    }
                    else -> {}
                }
            }
            return@flow
        }
        val statement = if (bodyJson != null) {
            requestClient.preparePost(url) {
                headers.forEach { (k, v) ->
                    if (!k.equals("Content-Type", ignoreCase = true)) {
                        this.headers.append(k, v)
                    }
                }
                setBody(TextContent(bodyJson, ContentType.Application.Json))
                applyStreamingTimeouts(requestClient)
            }
        } else {
            requestClient.prepareGet(url) {
                headers.forEach { (k, v) -> this.headers.append(k, v) }
                applyStreamingTimeouts(requestClient)
            }
        }
        statement.execute { response -> collectSseResponse(response, mobileCryptoToken) { emit(it) } }
    }.flowOn(Dispatchers.IO)

    private suspend fun decodeAndEmit(
        payload: String,
        mobileCryptoToken: String?,
        label: String,
        emitEvent: suspend (SseEvent) -> Unit,
    ) {
        try {
            decodeSsePayload(payload, mobileCryptoToken, NolaJson.Lenient)?.let { emitEvent(it) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: IllegalStateException) {
            throw e
        } catch (e: Exception) {
            runCatching { Log.w("SseClient", "Skipping undecodable $label frame") }
        }
    }

    private suspend fun collectSseResponse(
        response: HttpResponse,
        mobileCryptoToken: String?,
        emitEvent: suspend (SseEvent) -> Unit,
    ) {
        if (response.status.value !in 200..299) throw SseStatusException(response.status.value)
        val channel = response.bodyAsChannel()
        val dataLines = mutableListOf<String>()
        suspend fun flushFrame(): Boolean {
            val payload = sseFramePayload(dataLines) ?: return false
            dataLines.clear()
            if (payload == "[DONE]") return true
            decodeAndEmit(payload, mobileCryptoToken, "SSE", emitEvent)
            return false
        }
        while (!channel.isClosedForRead) {
            val line = channel.readUTF8Line() ?: break
            if (line.isEmpty()) {
                if (flushFrame()) break
            } else {
                sseDataLineValue(line)?.let(dataLines::add)
            }
        }
        if (dataLines.isNotEmpty()) flushFrame()
    }
}

internal fun sseDataLineValue(line: String): String? {
    if (!line.startsWith("data:")) return null
    val value = line.substringAfter("data:")
    return if (value.startsWith(" ")) value.drop(1) else value
}

internal fun sseFramePayload(dataLines: List<String>): String? =
    dataLines.takeIf { it.isNotEmpty() }?.joinToString("\n")?.trim()?.ifEmpty { null }

internal fun decodeSsePayload(
    payload: String,
    mobileCryptoToken: String?,
    json: Json = NolaJson.Lenient,
): SseEvent? {
    if (payload == "[DONE]") return null
    val rawObject = runCatching { json.parseToJsonElement(payload) as? JsonObject }.getOrNull() ?: return null
    if (rawObject.isEmpty()) return null

    val isEncrypted = rawObject.str("type") == "encrypted"
    val eventObject = if (isEncrypted) {
        val token = mobileCryptoToken
            ?: throw IllegalStateException("Encrypted SSE event requires a mobile bridge token")
        try {
            MobileCrypto.decryptJsonObject(json.decodeFromJsonElement<EncryptedEnvelope>(rawObject), token)
        } catch (e: Exception) {
            throw IllegalStateException("Failed to decrypt Web host SSE event", e)
        }
    } else rawObject

    if (eventObject.isEmpty() || eventObject.str("type") == "status_notice") return null
    decodeV2AgentEvent(eventObject)?.let { return it }
    try {
        val traceFields = eventObject.obj("trace")?.obj("payload")
        require(traceFields?.containsKey("delta") != true) { "Trace cannot carry assistant or tool body deltas" }
    } catch (e: Exception) {
        val source = if (isEncrypted) "Web host" else "Agent Host"
        throw IllegalStateException("Failed to decode $source SSE event", e)
    }
    decodeCoreProjectionHint(eventObject)?.let { return it }
    return try {
        decodeLegacyHostEvent(eventObject, json)
    } catch (e: Exception) {
        val source = if (isEncrypted) "Web host" else "Agent Host"
        runCatching { Log.w("SseClient", "Skipping unknown $source SSE event") }
        null
    }
}

private fun JsonElement.asPreviewString(): String =
    (this as? JsonPrimitive)?.contentOrNull ?: toString()

private fun decodeLegacyHostEvent(envelope: JsonObject, json: Json): SseEvent {
    val type = envelope.str("type")
    when (type) {
        "context_usage" -> return SseEvent.ContextUsageChanged(envelope)
        "submission_receipt" -> return SseEvent.SubmissionReceipt(
            envelope.getValue("receipt") as? JsonObject ?: error("Invalid submission receipt")
        )
        "assistant_journal_committed_v1" -> return SseEvent.AssistantJournal(envelope)
        "assistant_run_terminal_committed_v1" -> return SseEvent.AssistantTerminal(envelope)
    }
    if (type != "permission_request" && type != "device_tool_request") {
        envelope.obj("trace")?.let { traceObj ->
            return SseEvent.Trace(json.decodeFromJsonElement<AgentTraceEvent>(traceObj))
        }
    }
    if (type in setOf("turn_started", "turn_completed", "turn_failed", "turn_cancelled")) {
        return SseEvent.TurnLifecycle(envelope)
    }
    return when (type) {
        "permission_request" -> SseEvent.PermissionRequest(
            allowConversation = requireNotNull(envelope.bool("allow_conversation")) { "Missing permission scope eligibility" },
            id = envelope.str("id").orEmpty(),
            toolName = envelope.str("tool_name") ?: envelope.str("name") ?: "unknown",
            args = envelope.obj("args")?.mapValues { it.value.asPreviewString() } ?: emptyMap(),
            match = envelope.str("match").orEmpty(),
            reason = envelope.str("reason").orEmpty(),
            permissionInstructions = envelope.arr("permission_instructions")
                ?.let { json.decodeFromJsonElement<List<AgentPermissionInstruction>>(it) } ?: emptyList(),
            message = envelope.str("message").orEmpty(),
            supportsIntervention = envelope.bool("supports_intervention") ?: false,
            safeReviewText = envelope.str("safe_review_text")?.also {
                require(it.toByteArray(Charsets.UTF_8).size <= 32 * 1024) { "Host permission review exceeds limit" }
            },
            nonce = envelope.str("nonce"),
            hostId = envelope.str("host_id"),
            clientId = envelope.str("client_id"),
            sessionId = envelope.str("session_id"),
            taskId = envelope.str("task_id")?.takeIf { it.isNotBlank() },
            expiresAt = envelope.long("expires_at"),
            protocolVersion = envelope.int("protocol_version"),
            suggestedPrefix = envelope.str("suggested_prefix")?.trim()?.takeIf { it.isNotEmpty() },
        )
        "device_tool_request" -> {
            val arguments = envelope.obj("arguments") ?: JsonObject(emptyMap())
            SseEvent.DeviceToolRequest(
                id = envelope.str("id") ?: envelope.str("request_id") ?: "",
                nonce = envelope.str("nonce").orEmpty(),
                hostId = envelope.str("host_id").orEmpty(),
                clientId = envelope.str("client_id").orEmpty(),
                sessionId = envelope.str("session_id") ?: envelope.str("conversationId") ?: envelope.str("conversation_id") ?: "",
                toolName = envelope.str("tool_name") ?: envelope.str("name") ?: "unknown",
                capability = envelope.str("capability") ?: "none",
                arguments = arguments,
                args = (envelope.obj("args") ?: arguments).mapValues { it.value.asPreviewString() },
                expiresAt = envelope.long("expires_at") ?: 0L,
                protocolVersion = envelope.int("protocol_version") ?: 0,
            )
        }
        "external_session_started" -> SseEvent.ExternalSessionStarted(
            backendId = envelope.str("backend_id").orEmpty(),
            sessionId = envelope.str("session_id") ?: envelope.str("external_session_id") ?: "",
        )
        "task_stream_checkpoint" -> SseEvent.TaskStreamCheckpoint(
            conversationId = envelope.str("conversationId") ?: envelope.str("conversation_id") ?: "",
            cursor = (envelope.long("cursor") ?: 0L).coerceAtLeast(0L),
        )
        "error", "submission_rejected" -> SseEvent.Error(
            code = if (type == "submission_rejected") envelope.str("reason_code") else envelope.str("code"),
            message = envelope.str("message") ?: envelope.str("text") ?: "Unknown error",
        )
        else -> throw IllegalArgumentException("Unsupported Agent Host event type: $type")
    }
}

internal fun decodeHostTaskFrame(owner: String, cursor: Long, value: JsonElement?): SseEvent.TaskProjection {
    val obj = value as? JsonObject
    val rows = obj?.arr("tasks")
    val format = obj?.str("format")
    if (format != null) check(format == "task_list_v1" && rows != null) { "Unsupported Host task list format" }
    val isList = rows != null && (format == "task_list_v1" ||
        ("order" !in obj && rows.all { row ->
            val item = row as? JsonObject
            item != null && "title" in item && "status" in item && "owner_turn_id" !in item
        }))
    val plan = if (isList) {
        check(obj?.str("session_id") == owner && owner.isNotEmpty() && cursor >= 0) {
            "Host task list owner or cursor mismatch"
        }
        rows.orEmpty().mapNotNull { row ->
            val item = row as? JsonObject ?: return@mapNotNull null
            if (item.str("kind") != "todo") return@mapNotNull null
            com.nola.data.repository.ConversationProgressItem(
                id = item.getValue("id").jsonPrimitive.content,
                text = item.getValue("title").jsonPrimitive.content,
                status = item.getValue("status").jsonPrimitive.content,
            )
        }
    } else null
    return SseEvent.TaskProjection(owner, cursor, com.nola.core.decodeAgentCoreTaskProjection(value, owner), plan)
}

private fun decodeV2AgentEvent(envelope: JsonObject): SseEvent? {
    val type = envelope.str("type") ?: return null
    val convId = { envelope.str("conversation_id") ?: envelope.str("conversationId") ?: "" }
    return when (type) {
        "session_started" -> SseEvent.V2SessionStarted(envelope.str("session_id").orEmpty(), envelope.str("model").orEmpty())
        "text_delta" -> SseEvent.V2TextDelta(envelope.str("delta").orEmpty())
        "reasoning_delta" -> SseEvent.V2ReasoningDelta(envelope.str("delta").orEmpty())
        "tool_started" -> SseEvent.V2ToolStarted(envelope.str("call_id").orEmpty(), envelope.str("name").orEmpty())
        "tool_finished" -> SseEvent.V2ToolFinished(
            callId = envelope.str("call_id").orEmpty(),
            name = envelope.str("name").orEmpty(),
            isError = envelope.str("is_error") == "true",
            summary = envelope.str("summary").orEmpty(),
        )
        "compacted" -> {
            val tokensBefore = envelope.str("tokens_before")
            val tokensAfter = envelope.str("tokens_after")
            val summary = envelope.str("summary")?.takeIf { it.isNotBlank() } ?: when {
                tokensBefore != null && tokensAfter != null -> "Context compacted ($tokensBefore → $tokensAfter tokens)"
                tokensAfter != null -> "Context compacted ($tokensAfter tokens)"
                else -> "Context compacted"
            }
            SseEvent.V2Compacted(summary)
        }
        "ui_surface" -> envelope.obj("snapshot")?.let { SseEvent.V2UiSurface(it) }
        "permission_requested" -> SseEvent.V2PermissionRequested(
            requestId = envelope.str("request_id").orEmpty(),
            tool = envelope.str("tool").orEmpty(),
            reason = envelope.str("reason").orEmpty(),
            arguments = envelope["arguments"],
            safeReviewText = envelope.str("safe_review_text"),
            supportsIntervention = envelope.bool("supports_intervention") ?: false,
            allowSessionGrant = envelope.str("allow_session_grant") == "true",
            suggestedPrefix = envelope.str("suggested_prefix")?.trim()?.takeIf { it.isNotEmpty() },
        )
        "user_question" -> SseEvent.V2UserQuestion(
            requestId = envelope.str("request_id").orEmpty(),
            question = envelope.str("question").orEmpty(),
            options = envelope.arr("options")?.mapNotNull { (it as? JsonPrimitive)?.contentOrNull } ?: emptyList(),
        )
        "stream_reset" -> SseEvent.V2StreamReset
        "expert_reply" -> SseEvent.V2ExpertReply(
            roomId = envelope.str("room_id").orEmpty(),
            expertId = envelope.str("expert_id").orEmpty(),
            expertName = envelope.str("expert_name").orEmpty(),
            role = envelope.str("role").orEmpty(),
            content = envelope.str("content").orEmpty(),
        )
        "task_snapshot" -> SseEvent.V2TaskSnapshot(
            conversationId = convId(),
            cursor = (envelope.long("cursor") ?: 0L).coerceAtLeast(0L),
            payload = envelope,
        )
        "task_event" -> SseEvent.V2TaskEvent(
            conversationId = convId(),
            seq = (envelope.long("seq") ?: envelope.str("id")?.toLongOrNull() ?: 0L).coerceAtLeast(0L),
            kind = envelope.str("kind").orEmpty(),
            payload = envelope.obj("payload") ?: envelope,
        )
        "task_projection" -> decodeHostTaskFrame(
            envelope.str("conversationId") ?: envelope.str("conversation_id") ?: "",
            envelope.long("cursor") ?: 0L,
            envelope["taskProjection"] ?: envelope["task_projection"],
        )
        "conversation_removed" -> SseEvent.TaskStreamCheckpoint(
            conversationId = envelope.str("conversationId").orEmpty(),
            cursor = envelope.long("cursor") ?: 0L,
            removed = true,
        )
        "turn_completed" -> SseEvent.V2TurnCompleted(envelope.str("session_id").orEmpty(), envelope.str("final_text").orEmpty())
        else -> null
    }
}

/** Current Host control publications are not assistant text or permission grants. */
private fun decodeCoreProjectionHint(envelope: JsonObject): SseEvent.CoreProjectionHint? {
    val type = envelope.str("type") ?: return null
    val payload = when (type) {
        "core_task_updated" -> "task"
        "core_skill_runtime_updated" -> "update"
        "core_capabilities_activated" -> "capability_ids"
        "core_permission_projection_updated" -> "permission_projection"
        "core_memory_runtime_projection_updated" -> "memory_runtime_projection"
        else -> return null
    }
    require(envelope.str("protocol_version") == "1")
    val conversation = requireNotNull(envelope.str("session_id")).also { require(it.isNotBlank()) }
    if (type == "core_capabilities_activated") require(envelope[payload] is kotlinx.serialization.json.JsonArray)
    else require(envelope[payload] is JsonObject)
    return SseEvent.CoreProjectionHint(conversation, type)
}

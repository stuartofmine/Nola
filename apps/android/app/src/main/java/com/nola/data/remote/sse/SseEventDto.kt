package org.nola.app.sse // intentionally not com.nola to avoid DTO serialization recursion

import com.nola.agent.trace.AgentTraceEvent
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive

// Place SseEvent DTO in a separate package to avoid name collision with domain model
// These are the raw SSE wire-format events

@Serializable
data class SseEventDto(
    @SerialName("allow_conversation") val allowConversation: Boolean? = null,
    val trace: AgentTraceEvent? = null,
    val type: String? = null,
    val text: String? = null,
    val delta: String? = null,
    val id: String? = null,
    @SerialName("request_id") val requestId: String? = null,
    val name: String? = null,
    val args: JsonObject? = null,
    val display: String? = null,
    val error: JsonElement? = null,
    val sensitive: JsonElement? = null,
    val meta: JsonObject? = null,
    @SerialName("tool_name") val toolName: String? = null,
    val match: String? = null,
    val reason: String? = null,
    @SerialName("permission_instructions") val permissionInstructions: List<com.nola.core.AgentPermissionInstruction> = emptyList(),
    val message: String? = null,
    val code: String? = null,
    @SerialName("reason_code") val reasonCode: String? = null,
    @SerialName("safe_review_text") val safeReviewText: String? = null,
    @SerialName("supports_intervention") val supportsIntervention: Boolean = true,
    val nonce: String? = null,
    @SerialName("host_id") val hostId: String? = null,
    @SerialName("client_id") val clientId: String? = null,
    @SerialName("session_id") val sessionId: String? = null,
    @SerialName("task_id") val taskId: String? = null,
    @SerialName("submission_id") val submissionId: String? = null,
    @SerialName("backend_id") val backendId: String? = null,
    @SerialName("external_session_id") val externalSessionId: String? = null,
    @SerialName("expires_at") val expiresAt: Long? = null,
    @SerialName("protocol_version") val protocolVersion: Int? = null,
    val capability: String? = null,
    val arguments: JsonObject? = null,
    val conversationId: String? = null,
    @SerialName("conversation_id") val conversationIdSnake: String? = null,
    val cursor: Long? = null,
    val taskProjection: JsonElement? = null,
    @SerialName("task_projection") val taskProjectionSnake: JsonElement? = null,
    val revision: Long? = null,
    @SerialName("source_host_id") val sourceHostId: String? = null,
    @SerialName("room_id") val roomId: String? = null,
    @SerialName("expert_id") val expertId: String? = null,
    @SerialName("expert_name") val expertName: String? = null,
    val role: String? = null,
    val content: String? = null,
    val seq: Long? = null,
    val kind: String? = null,
    val payload: JsonObject? = null,
) {
    fun toDomain(rawEnvelope: JsonObject? = null): com.nola.data.remote.sse.SseEvent {
        if (type == "context_usage") return com.nola.data.remote.sse.SseEvent.ContextUsageChanged(requireNotNull(rawEnvelope))
        if (type == "submission_receipt") return com.nola.data.remote.sse.SseEvent.SubmissionReceipt(
            requireNotNull(rawEnvelope).getValue("receipt").let { it as? JsonObject ?: error("Invalid submission receipt") })
        // Publication envelopes must not be swallowed by their nested diagnostic trace.
        if (type == "assistant_journal_committed_v1") return com.nola.data.remote.sse.SseEvent.AssistantJournal(requireNotNull(rawEnvelope))
        if (type == "assistant_run_terminal_committed_v1") return com.nola.data.remote.sse.SseEvent.AssistantTerminal(requireNotNull(rawEnvelope))
        trace?.let {
            if (type != "permission_request") return com.nola.data.remote.sse.SseEvent.Trace(it)
        }
        if (type in setOf(
            "turn_started",
            "turn_completed",
            "turn_failed",
            "turn_cancelled"
            ) && rawEnvelope != null
        ) {
            val lifecycle = com.nola.data.remote.sse.SseEvent.TurnLifecycle(rawEnvelope)
            return lifecycle
        }
        return when (type) {
            "permission_request" -> com.nola.data.remote.sse.SseEvent.PermissionRequest(
                allowConversation = requireNotNull(allowConversation) { "Missing permission scope eligibility" },
                id = id ?: "",
                toolName = toolName ?: name ?: "unknown",
                args = args?.mapValues { it.value.asPreviewString() } ?: emptyMap(),
                match = match ?: "",
                reason = reason ?: "",
                permissionInstructions = permissionInstructions,
                message = message ?: "",
                supportsIntervention = supportsIntervention,
                safeReviewText = safeReviewText?.also {
                    require(it.toByteArray(Charsets.UTF_8).size <= 32 * 1024) { "Host permission review exceeds limit" }
                },
                nonce = nonce,
                hostId = hostId,
                clientId = clientId,
                sessionId = sessionId,
                taskId = taskId?.takeIf { it.isNotBlank() },
                expiresAt = expiresAt,
                protocolVersion = protocolVersion
            )
            "device_tool_request" -> com.nola.data.remote.sse.SseEvent.DeviceToolRequest(
                id = id ?: requestId ?: "",
                nonce = nonce ?: "",
                hostId = hostId ?: "",
                clientId = clientId ?: "",
                sessionId = sessionId ?: conversationId ?: conversationIdSnake ?: "",
                toolName = toolName ?: name ?: "unknown",
                capability = capability ?: "none",
                arguments = arguments ?: JsonObject(emptyMap()),
                args = args?.mapValues { it.value.asPreviewString() }
                    ?: arguments?.mapValues { it.value.asPreviewString() }
                    ?: emptyMap(),
                expiresAt = expiresAt ?: 0,
                protocolVersion = protocolVersion ?: 0
            )
            "external_session_started" -> com.nola.data.remote.sse.SseEvent.ExternalSessionStarted(
                backendId = backendId ?: "",
                sessionId = sessionId ?: externalSessionId ?: ""
            )
            "stream_reset" -> com.nola.data.remote.sse.SseEvent.V2StreamReset
            "expert_reply" -> com.nola.data.remote.sse.SseEvent.V2ExpertReply(
                roomId = roomId.orEmpty(),
                expertId = expertId.orEmpty(),
                expertName = expertName.orEmpty(),
                role = role.orEmpty(),
                content = content ?: text.orEmpty(),
            )
            "task_snapshot" -> com.nola.data.remote.sse.SseEvent.V2TaskSnapshot(
                conversationId = conversationId ?: conversationIdSnake.orEmpty(),
                cursor = cursor?.coerceAtLeast(0) ?: 0,
                payload = rawEnvelope ?: JsonObject(emptyMap()),
            )
            "task_event" -> com.nola.data.remote.sse.SseEvent.V2TaskEvent(
                conversationId = conversationId ?: conversationIdSnake.orEmpty(),
                seq = (seq ?: id?.toLongOrNull() ?: 0L).coerceAtLeast(0),
                kind = kind.orEmpty(),
                payload = payload ?: rawEnvelope ?: JsonObject(emptyMap()),
            )
            "task_projection" -> {
                val convId = conversationId ?: conversationIdSnake.orEmpty()
                com.nola.data.remote.sse.SseEvent.TaskProjection(
                    conversationId = convId,
                    cursor = cursor?.coerceAtLeast(0) ?: 0,
                    projection = com.nola.core.decodeAgentCoreTaskProjection(
                        taskProjection ?: taskProjectionSnake,
                        convId,
                    ),
                )
            }
            "task_stream_checkpoint" -> com.nola.data.remote.sse.SseEvent.TaskStreamCheckpoint(
                conversationId = conversationId ?: conversationIdSnake.orEmpty(),
                cursor = cursor?.coerceAtLeast(0) ?: 0,
            )
            "error", "submission_rejected" -> com.nola.data.remote.sse.SseEvent.Error(
                code = if (type == "submission_rejected") reasonCode else code,
                message = message ?: text ?: "Unknown error"
            )
            else -> throw IllegalArgumentException("Unsupported Agent Host event type: $type")
        }
    }

    private fun JsonElement.asPreviewString(): String = when (this) {
        is JsonPrimitive -> jsonPrimitive.contentOrNull ?: toString()
        else -> toString()
    }

    private fun JsonElement?.asBoolish(): Boolean {
        val raw = (this as? JsonPrimitive)?.contentOrNull?.trim()?.lowercase() ?: return false
        return raw in setOf("true", "1", "yes", "y", "on")
    }
}

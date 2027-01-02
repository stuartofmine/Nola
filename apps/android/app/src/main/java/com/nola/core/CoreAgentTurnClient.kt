// SPDX-License-Identifier: AGPL-3.0-only
@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package com.nola.core

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write

// New Core reports status explicitly, including successful non-text replies.
// Older v2 streams expose only cancellation and the optional stop reason.
internal fun JsonObject.coreTurnStatus(): String? = when {
    this["cancelled"] == JsonPrimitive(true) -> "cancelled"
    else -> str("status") ?: str("stop_reason")?.let { "incomplete" }
}

/**
 * Normalized events and interactive host callback requests emitted by the unified
 * Rust Core `AgentEngine` turn pump (`nola_core_agent_turn_*`).
 */
sealed interface CoreAgentTurnEvent {
    data class UserMessageCommitted(val conversationId: String, val messageId: String) : CoreAgentTurnEvent
    data class SessionStarted(val sessionId: String, val runId: String, val model: String) : CoreAgentTurnEvent
    data class TextDelta(val delta: String) : CoreAgentTurnEvent
    data class ReasoningDelta(val delta: String) : CoreAgentTurnEvent
    data object StreamReset : CoreAgentTurnEvent
    data class ModelRetry(val message: String) : CoreAgentTurnEvent
    data class ToolStarted(
        val callId: String,
        val name: String,
        val arguments: JsonElement?,
        val displayCategory: String?,
        val isPlumbing: Boolean,
    ) : CoreAgentTurnEvent

    data class ToolFinished(
        val callId: String,
        val name: String,
        val isError: Boolean,
        val summary: String,
        val fullOutputRef: String?,
        val cancelled: Boolean = false,
    ) : CoreAgentTurnEvent

    data class Compacted(
        val tokensBefore: Int,
        val tokensAfter: Int,
        val microTools: Int,
        val summaryMessages: Int,
    ) : CoreAgentTurnEvent

    data class JournalCommitted(val frame: JsonObject) : CoreAgentTurnEvent

    /** On-device inference callback (ONLY fired when `route.mode == "local_host"`). */
    data class LocalModelRequest(val requestId: String, val payload: JsonObject) : CoreAgentTurnEvent

    /** OS-native device tool callback (Calendar, Location, Clipboard, etc.). */
    data class DeviceToolRequest(
        val requestId: String,
        val toolName: String,
        val arguments: JsonObject,
        val readOnly: Boolean,
        /** What of this phone the tool needs. */
        val capability: String,
        val conversationId: String?,
        val runId: String?,
        val expiresAtMs: Long?,
    ) : CoreAgentTurnEvent

    /** Native permission / approval confirmation callback. */
    data class ApprovalRequest(
        val conversationId: String?,
        val runId: String?,
        val allowSessionGrant: Boolean,
        val targetPreview: String?,
        val expiresAtMs: Long,
        val requestId: String,
        val tool: String,
        /** What this phone is asked to do, or null for a tool of Core. */
        val capability: String?,
        val arguments: JsonElement?,
        val reason: String,
    ) : CoreAgentTurnEvent

    /** Interactive user question callback from `request_user_input`. */
    data class UserQuestion(
        val requestId: String,
        val question: String,
        val options: List<String>,
    ) : CoreAgentTurnEvent

    data class TurnCompleted(
        val sessionId: String,
        val runId: String,
        val steps: Int,
        val finalText: String,
        val stopReason: String?,
        val cancelled: Boolean,
        val usage: JsonObject?,
        val status: String? = null,
        val replyProgress: com.nola.domain.model.ReplyProgress? = null,
    ) : CoreAgentTurnEvent

    data class TurnFailed(
        val error: String,
        val canonicalError: CanonicalError?,
        val cancelled: Boolean,
        val code: String? = null,
    ) : CoreAgentTurnEvent
}

/**
 * Active handle for a Core-owned `AgentEngine` multi-step turn pump.
 * Safe to cancel from any thread; guaranteed to free native memory on completion or cancellation.
 */
class CoreAgentTurnSession internal constructor(
    initialHandle: Long,
) : AutoCloseable {
    private val handleLock = ReentrantReadWriteLock()
    @Volatile
    private var handle: Long = initialHandle
    private val closed = AtomicBoolean(false)
    private val json = NolaJson.Default

    fun respond(payload: JsonObject): Boolean {
        val raw = handleLock.read {
            val h = handle
            if (closed.get() || h == 0L) return false
            AgentCoreNative.nativeAgentTurnRespond(
                h,
                payload.toString().toByteArray(Charsets.UTF_8),
            )
        } ?: return false
        val obj = runCatching {
            json.parseToJsonElement(raw.toString(Charsets.UTF_8)) as? JsonObject
        }.getOrNull()
        return obj?.get("ok")?.jsonPrimitive?.booleanOrNull == true
    }

    fun respondApproval(
        requestId: String,
        conversationId: String,
        decision: AndroidAgentPermissionUserDecision,
    ): Boolean = respond(
        buildJsonObject {
            put("request_id", requestId)
            put("conversation_id", conversationId)
            put("decision", decision.wireValue)
            put("approved", decision == AndroidAgentPermissionUserDecision.AllowOnce ||
                decision == AndroidAgentPermissionUserDecision.AllowConversation)
        },
    )

    fun respondDeviceTool(
        requestId: String,
        output: JsonElement,
        isError: Boolean = false,
        errorCode: String? = null,
        summary: String? = null,
        conversationId: String? = null,
        runId: String? = null,
    ): Boolean = respond(
        buildJsonObject {
            put("request_id", requestId)
            conversationId?.let { put("conversation_id", it) }
            runId?.let { put("run_id", it) }
            put("is_error", isError)
            put("output", output)
            if (summary != null) put("summary", summary)
            if (isError && summary != null) put("error", summary)
            if (!errorCode.isNullOrBlank()) put("error_code", errorCode)
        },
    )

    fun respondUserQuestion(requestId: String, answer: String?, cancelled: Boolean = false): Boolean = respond(
        buildJsonObject {
            put("request_id", requestId)
            put("cancelled", cancelled)
            if (answer != null) put("answer", answer)
        },
    )

    fun cancel() {
        handleLock.read {
            val h = handle
            if (!closed.get() && h != 0L) {
                AgentCoreNative.nativeAgentTurnCancel(h)
            }
        }
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        handleLock.read {
            val h = handle
            if (h != 0L) {
                AgentCoreNative.nativeAgentTurnCancel(h)
            }
        }
        handleLock.write {
            val h = handle
            handle = 0L
            if (h != 0L) {
                AgentCoreNative.nativeAgentTurnFree(h)
            }
        }
    }

    fun events(pollWaitMs: Int = 200): Flow<CoreAgentTurnEvent> = flow {
        try {
            while (!closed.get()) {
                currentCoroutineContext().ensureActive()
                val raw = handleLock.read {
                    val h = handle
                    if (closed.get() || h == 0L) null else AgentCoreNative.nativeAgentTurnPoll(h, pollWaitMs)
                } ?: break
                val obj = runCatching {
                    json.parseToJsonElement(raw.toString(Charsets.UTF_8)) as? JsonObject
                }.getOrNull() ?: continue
                when (obj["kind"]?.jsonPrimitive?.contentOrNull) {
                    "idle", "engine_turn_completed" -> continue
                    "eof" -> break
                    "user_message_committed" -> emit(
                        CoreAgentTurnEvent.UserMessageCommitted(
                            conversationId = obj["conversation_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            messageId = obj["message_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                        ),
                    )
                    "session_started" -> emit(
                        CoreAgentTurnEvent.SessionStarted(
                            sessionId = obj["session_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            runId = obj["run_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            model = obj["model"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                        ),
                    )
                    "text_delta" -> {
                        val delta = obj["delta"]?.jsonPrimitive?.contentOrNull.orEmpty()
                        if (delta.isNotEmpty()) emit(CoreAgentTurnEvent.TextDelta(delta))
                    }
                    "reasoning_delta" -> {
                        val delta = obj["delta"]?.jsonPrimitive?.contentOrNull.orEmpty()
                        if (delta.isNotEmpty()) emit(CoreAgentTurnEvent.ReasoningDelta(delta))
                    }
                    "stream_reset" -> emit(CoreAgentTurnEvent.StreamReset)
                    "model_retry" -> obj["message"]?.jsonPrimitive?.contentOrNull?.let { emit(CoreAgentTurnEvent.ModelRetry(it)) }
                    "tool_started" -> {
                        val meta = obj["meta"] as? JsonObject
                        emit(
                            CoreAgentTurnEvent.ToolStarted(
                                callId = obj["call_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                                name = obj["name"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                                arguments = obj["arguments"],
                                displayCategory = meta?.get("display_category")?.jsonPrimitive?.contentOrNull,
                                isPlumbing = meta?.get("is_plumbing")?.jsonPrimitive?.booleanOrNull == true,
                            ),
                        )
                    }
                    "tool_finished" -> emit(
                        CoreAgentTurnEvent.ToolFinished(
                            callId = obj["call_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            name = obj["name"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            isError = obj["is_error"]?.jsonPrimitive?.booleanOrNull == true,
                            summary = obj["summary"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            fullOutputRef = obj["full_output_ref"]?.jsonPrimitive?.contentOrNull,
                            cancelled = obj["cancelled"] == JsonPrimitive(true),
                        ),
                    )
                    "compacted" -> emit(
                        CoreAgentTurnEvent.Compacted(
                            tokensBefore = obj["tokens_before"]?.jsonPrimitive?.intOrNull ?: 0,
                            tokensAfter = obj["tokens_after"]?.jsonPrimitive?.intOrNull ?: 0,
                            microTools = obj["micro_tools"]?.jsonPrimitive?.intOrNull ?: 0,
                            summaryMessages = obj["summary_messages"]?.jsonPrimitive?.intOrNull ?: 0,
                        ),
                    )
                    "journal_committed" -> (obj["frame"] as? JsonObject)?.let {
                        emit(CoreAgentTurnEvent.JournalCommitted(it))
                    }
                    "local_model_request" -> emit(
                        CoreAgentTurnEvent.LocalModelRequest(
                            requestId = obj["request_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            payload = obj,
                        ),
                    )
                    "device_tool_request" -> emit(
                        CoreAgentTurnEvent.DeviceToolRequest(
                            requestId = obj["request_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            toolName = obj["tool_name"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            arguments = (obj["arguments"] as? JsonObject) ?: JsonObject(emptyMap()),
                            readOnly = obj["read_only"]?.jsonPrimitive?.booleanOrNull == true,
                            capability = obj["capability"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            conversationId = obj["conversation_id"]?.jsonPrimitive?.contentOrNull,
                            runId = obj["run_id"]?.jsonPrimitive?.contentOrNull,
                            expiresAtMs = obj["expires_at_ms"]?.jsonPrimitive?.longOrNull,
                        ),
                    )
                    "approval_request" -> emit(
                        CoreAgentTurnEvent.ApprovalRequest(
                            conversationId = obj["conversation_id"]?.jsonPrimitive?.contentOrNull,
                            runId = obj["run_id"]?.jsonPrimitive?.contentOrNull,
                            targetPreview = obj["target_preview"]?.jsonPrimitive?.contentOrNull,
                            allowSessionGrant = obj["allow_session_grant"]?.jsonPrimitive?.booleanOrNull == true,
                            expiresAtMs = obj["expires_at_ms"]?.jsonPrimitive?.longOrNull ?: (System.currentTimeMillis() + 300_000L),
                            requestId = obj["request_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            tool = obj["tool"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            capability = obj["capability"]?.jsonPrimitive?.contentOrNull,
                            arguments = obj["arguments"],
                            reason = obj["reason"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                        ),
                    )
                    "user_question" -> emit(
                        CoreAgentTurnEvent.UserQuestion(
                            requestId = obj["request_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            question = obj["question"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            options = (obj["options"] as? JsonArray)
                                ?.mapNotNull { it.jsonPrimitive.contentOrNull }
                                .orEmpty(),
                        ),
                    )
                    "turn_completed" -> {
                        val status = obj.coreTurnStatus()
                        emit(
                            CoreAgentTurnEvent.TurnCompleted(
                                sessionId = obj["session_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                                runId = obj["run_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                                steps = obj["steps"]?.jsonPrimitive?.intOrNull ?: 0,
                                finalText = obj["final_text"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                                stopReason = obj["stop_reason"]?.jsonPrimitive?.contentOrNull,
                                cancelled = status == "cancelled",
                                usage = obj["usage"] as? JsonObject,
                                status = status,
                                replyProgress = com.nola.domain.model.ReplyProgress.decode(obj["reply_progress"]),
                            ),
                        )
                        break
                    }
                    "turn_failed" -> {
                        val canon = (obj["canonical_error"] as? JsonObject)?.let {
                            CanonicalErrorParser.parseFromJsonObject(it)
                        }
                        emit(
                            CoreAgentTurnEvent.TurnFailed(
                                error = obj["error"]?.jsonPrimitive?.contentOrNull ?: "Turn failed",
                                canonicalError = canon,
                                code = obj["code"]?.jsonPrimitive?.contentOrNull ?: canon?.code,
                                cancelled = obj["cancelled"]?.jsonPrimitive?.booleanOrNull == true,
                            ),
                        )
                        break
                    }
                }
            }
        } finally {
            close()
        }
    }.flowOn(Dispatchers.IO)
}

/**
 * Entry point for running full multi-step turns inside Rust Core's authoritative `AgentEngine`.
 */
object CoreAgentTurnClient {
    val isAvailable: Boolean
        get() = AgentCoreNative.isAgentTurnAvailable

    fun start(applicationHandle: Long, request: JsonObject): CoreAgentTurnSession {
        check(isAvailable) { "Rust Core AgentEngine turn pump is unavailable" }
        check(applicationHandle != 0L) { "Invalid NolaCoreApplication handle" }
        val handle = AgentCoreNative.nativeAgentTurnStart(
            applicationHandle,
            request.toString().toByteArray(Charsets.UTF_8),
        )
        check(handle != 0L) { "Failed to start Core AgentEngine turn pump" }
        return CoreAgentTurnSession(handle)
    }
}

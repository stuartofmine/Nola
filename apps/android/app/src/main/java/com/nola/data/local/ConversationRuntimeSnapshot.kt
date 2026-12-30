// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.local

import com.nola.core.CanonicalError
import com.nola.core.CanonicalErrorParser
import com.nola.core.TaskAssignment
import com.nola.core.nonBlankExactStr
import com.nola.domain.model.ReplyAttribution
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

enum class ConversationPhase(val wireValue: String) {
    IDLE("idle"),
    RUNNING("running"),
    WAITING_INTERACTION("waiting_interaction"),
    CANCELLING("cancelling"),
    FAILED("failed");

    companion object {
        fun fromWire(raw: String?): ConversationPhase =
            entries.firstOrNull { it.wireValue == raw } ?: IDLE
    }
}

data class ConversationControlState(
    val activeToolsetIds: List<String> = emptyList(),
    val draftText: String = "",
    val draftAttachments: List<JsonElement> = emptyList(),
    val draftExperts: List<JsonElement> = emptyList(),
    val permissionProfile: String? = null,
    val planMode: Boolean = false,
    val projectionCursor: Long = 0L,
    val modelOverride: String? = null,
    val reasoningEffort: String? = null,
    val updatedAtMs: Long = 0L,
)

data class ConversationControlPatch(
    val activeToolsetIds: List<String>? = null,
    val draftText: String? = null,
    val permissionProfile: String? = null,
    val planMode: Boolean? = null,
    val projectionCursor: Long? = null,
    val modelOverride: String? = null,
    val clearModelOverride: Boolean = false,
    val reasoningEffort: String? = null,
    val clearReasoningEffort: Boolean = false,
    val executionBackend: String? = null,
) {
    fun toJsonObject(): JsonObject = buildJsonObject {
        draftText?.let { put("draft_text", it) }
        activeToolsetIds?.let { ids -> put("active_toolset_ids", JsonArray(ids.map { JsonPrimitive(it) })) }
        permissionProfile?.let { put("permission_profile", it) }
        planMode?.let { put("plan_mode", it) }
        projectionCursor?.let { put("projection_cursor", it) }
        if (clearModelOverride) {
            put("model_override", JsonNull)
        } else {
            modelOverride?.let { put("model_override", it) }
        }
        if (clearReasoningEffort) {
            put("reasoning_effort", JsonNull)
        } else {
            reasoningEffort?.let { put("reasoning_effort", it) }
        }
        executionBackend?.let { put("execution_backend", it) }
    }
}

data class RuntimePendingInteraction(
    val kind: String,
    val requestId: String,
    val conversationId: String,
    val runId: String? = null,
    val toolName: String? = null,
    val targetKey: String? = null,
    val reason: String? = null,
    val title: String? = null,
    val explanation: String? = null,
    val arguments: JsonElement? = null,
    val riskLevel: String? = null,
    val allowSessionGrant: Boolean? = null,
    val targetPreview: String? = null,
    val suggestedPrefix: String? = null,
    val capability: String? = null,
    val clientId: String? = null,
    val question: String? = null,
    val options: List<String> = emptyList(),
    val createdAtMs: Long? = null,
    val expiresAtMs: Long? = null,
)

data class RuntimeToolCallRecord(
    val callId: String,
    val name: String,
    val arguments: JsonElement? = null,
    val status: String = "unknown",
    val isError: Boolean = false,
    val summary: String = "",
    val startedAtMs: Long = 0L,
    val finishedAtMs: Long? = null,
    val stage: String? = null,
    val title: String? = null,
    val cancelled: Boolean = false,
)

data class RuntimeTokenUsage(
    val inputTokens: Long = 0L,
    val outputTokens: Long = 0L,
    val cacheReadTokens: Long = 0L,
    val cacheWriteTokens: Long = 0L,
    val reasoningTokens: Long = 0L,
    val usageReported: Boolean = false,
)

data class RuntimeStageSummary(
    val stage: String,
    val count: Int = 1,
    val startedAtMs: Long = 0L,
    val updatedAtMs: Long = 0L,
)

data class LiveTurnSnapshot(
    val runId: String,
    val model: String,
    val text: String,
    val reasoning: String,
    val toolCalls: List<RuntimeToolCallRecord> = emptyList(),
    val usage: RuntimeTokenUsage? = null,
    val stage: String? = null,
    val stageTimeline: List<RuntimeStageSummary> = emptyList(),
    val stageDetail: String? = null,
    val compactionNotice: String? = null,
    val startedAtMs: Long,
    val updatedAtMs: Long,
    val replyAttribution: ReplyAttribution? = null,
    val executionBackend: String? = null,
    val resolvedModel: String? = null,
    val reasoningEffort: String? = null,
    val stepCount: Int? = null,
    val replyProgress: com.nola.domain.model.ReplyProgress? = null,
    val uiSurfaces: List<JsonElement> = emptyList(),
    val expertReplies: List<JsonElement> = emptyList(),
)

data class BackgroundTaskSummary(
    val id: String,
    val title: String = "",
    val role: String = "",
    val status: String = "",
    val kind: String = "",
    val summary: String? = null,
    val activeTool: String? = null,
    val steps: Int = 0,
    val parentTaskId: String? = null,
    val childSessionId: String? = null,
    val worktreePath: String? = null,
    val branch: String? = null,
    val updatedAtMs: Long = 0L,
    val executionBackend: String? = null,
    val resolvedModel: String? = null,
    val reasoningEffort: String? = null,
    val waitingForCoordinator: Boolean = false,
    val verifyCheckNumber: Int? = null,
    val assignment: TaskAssignment? = null,
    val claimedByNodeId: String? = null,
    val modelSource: String? = null,
    val view: JsonElement? = null,
)

data class QueuedMessageItem(
    val id: String,
    val content: String,
    val mode: String = "queue",
    val createdAtMs: Long = 0L,
)

data class ConversationQueueResponse(
    val item: QueuedMessageItem? = null,
    val queuedMessages: List<QueuedMessageItem> = emptyList(),
    val cancelledActiveRun: Boolean = false,
    val removed: Boolean = false,
)

data class ConversationRuntimeSnapshot(
    val schemaVersion: Int,
    val conversationId: String,
    val revision: Long,
    val phase: ConversationPhase,
    val activeRunId: String?,
    val liveTurn: LiveTurnSnapshot?,
    val pendingInteractions: List<RuntimePendingInteraction>,
    val queuedMessages: List<QueuedMessageItem> = emptyList(),
    val control: ConversationControlState,
    val backgroundTasks: List<BackgroundTaskSummary> = emptyList(),
    val lastError: String?,
    val lastErrorDetail: CanonicalError? = null,
    val updatedAtMs: Long,
    val handoff: com.nola.data.remote.api.HandoffStatus? = null,
    val follow: String? = null,
) {
    /** FIFO-ordered pending permission approvals owned by this conversation. */
    fun pendingApprovals(): List<RuntimePendingInteraction> =
        pendingInteractions.filter { it.kind == "approval" }

    /** FIFO-ordered pending user questions owned by this conversation. */
    fun pendingQuestions(): List<RuntimePendingInteraction> =
        pendingInteractions.filter { it.kind == "user_question" || it.kind == "question" }
}

internal object ConversationRuntimeSnapshotDecoder {
    fun decode(fallbackConversationId: String, element: JsonElement): ConversationRuntimeSnapshot {
        val obj = element as? JsonObject ?: JsonObject(emptyMap())
        val controlObj = obj["control"] as? JsonObject ?: JsonObject(emptyMap())
        val control = ConversationControlState(
            draftText = controlObj.str("draft_text").orEmpty(),
            draftAttachments = (controlObj["draft_attachments"] as? JsonArray).orEmpty().toList(),
            draftExperts = (controlObj["draft_experts"] as? JsonArray).orEmpty().toList(),
            activeToolsetIds = (controlObj["active_toolset_ids"] as? JsonArray).orEmpty().mapNotNull { (it as? JsonPrimitive)?.content },
            permissionProfile = controlObj.str("permission_profile"),
            planMode = controlObj.bool("plan_mode") ?: false,
            projectionCursor = controlObj.long("projection_cursor") ?: 0L,
            modelOverride = controlObj.str("model_override"),
            reasoningEffort = controlObj.str("reasoning_effort"),
            updatedAtMs = controlObj.long("updated_at_ms") ?: 0L,
        )
        val liveObj = obj["live_turn"] as? JsonObject
        val liveTurn = liveObj?.let {
            val toolCalls = (it["tool_calls"] as? JsonArray)
                .orEmpty()
                .mapNotNull { item ->
                    val tc = item as? JsonObject ?: return@mapNotNull null
                    val callId = tc.str("call_id")?.takeIf { id -> id.isNotBlank() } ?: return@mapNotNull null
                    RuntimeToolCallRecord(
                        callId = callId,
                        name = tc.str("name").orEmpty(),
                        arguments = tc["arguments"]?.takeUnless { arg -> arg is JsonNull },
                        status = tc.str("status") ?: "unknown",
                        isError = tc.bool("is_error") ?: false,
                        cancelled = tc["cancelled"] == JsonPrimitive(true),
                        summary = tc.str("summary").orEmpty(),
                        startedAtMs = tc.long("started_at_ms") ?: 0L,
                        finishedAtMs = tc.long("finished_at_ms"),
                        stage = tc.str("stage"),
                        title = tc.str("title"),
                    )
                }
            val usage = (it["usage"] as? JsonObject)?.let { u ->
                RuntimeTokenUsage(
                    inputTokens = u.long("input_tokens") ?: 0L,
                    outputTokens = u.long("output_tokens") ?: 0L,
                    cacheReadTokens = u.long("cache_read_tokens") ?: 0L,
                    cacheWriteTokens = u.long("cache_write_tokens") ?: 0L,
                    reasoningTokens = u.long("reasoning_tokens") ?: 0L,
                    usageReported = u.bool("usage_reported") ?: false,
                )
            }
            val stageTimeline = (it["stage_timeline"] as? JsonArray)
                .orEmpty()
                .mapNotNull { item ->
                    val st = item as? JsonObject ?: return@mapNotNull null
                    val stageName = st.str("stage")?.takeIf { s -> s.isNotBlank() } ?: return@mapNotNull null
                    RuntimeStageSummary(
                        stage = stageName,
                        count = st.int("count") ?: 1,
                        startedAtMs = st.long("started_at_ms") ?: 0L,
                        updatedAtMs = st.long("updated_at_ms") ?: 0L,
                    )
                }
            LiveTurnSnapshot(
                runId = it.str("run_id").orEmpty(),
                model = it.str("model").orEmpty(),
                text = it.str("text").orEmpty(),
                reasoning = it.str("reasoning").orEmpty(),
                toolCalls = toolCalls,
                usage = usage,
                stage = it.str("stage"),
                stageTimeline = stageTimeline,
                stageDetail = it.str("stage_detail"),
                compactionNotice = it.str("compaction_notice"),
                startedAtMs = it.long("started_at_ms") ?: 0L,
                updatedAtMs = it.long("updated_at_ms") ?: 0L,
                replyAttribution = ReplyAttribution.parseOptionalFromMessageJson(
                    messageObj = it,
                    fallbackExecutionBackend = it.str("execution_backend"),
                ),
                executionBackend = it.str("execution_backend"),
                resolvedModel = it.str("resolved_model"),
                reasoningEffort = it.str("reasoning_effort"),
                uiSurfaces = (it["ui_surfaces"] as? JsonArray).orEmpty().toList(),
                expertReplies = (it["expert_replies"] as? JsonArray).orEmpty().toList(),
                stepCount = it.int("step_count"),
                replyProgress = com.nola.domain.model.ReplyProgress.decode(it["reply_progress"]),
            )
        }
        val pending = (obj["pending_interactions"] as? JsonArray)
            .orEmpty()
            .mapNotNull { item ->
                val p = item as? JsonObject ?: return@mapNotNull null
                val requestId = p.str("request_id")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
                val kind = p.str("kind")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
                val options = (p["options"] as? JsonArray)
                    .orEmpty()
                    .mapNotNull { (it as? JsonPrimitive)?.contentOrNull }
                RuntimePendingInteraction(
                    kind = kind,
                    requestId = requestId,
                    conversationId = p.str("conversation_id") ?: fallbackConversationId,
                    runId = p.str("run_id"),
                    toolName = p.str("tool_name"),
                    targetKey = p.str("target_key"),
                    reason = p.str("reason"),
                    title = p.str("title"),
                    explanation = p.str("explanation"),
                    arguments = p["arguments"]?.takeUnless { it is JsonNull },
                    riskLevel = p.str("risk_level"),
                    allowSessionGrant = p.bool("allow_session_grant"),
                    targetPreview = p.str("target_preview"),
                    suggestedPrefix = p.str("suggested_prefix"),
                    capability = p.str("capability"),
                    clientId = p.str("client_id"),
                    question = p.str("question"),
                    options = options,
                    createdAtMs = p.long("created_at_ms"),
                    expiresAtMs = p.long("expires_at_ms"),
                )
            }
        val backgroundTasks = (obj["background_tasks"] as? JsonArray)
            .orEmpty()
            .mapNotNull { item ->
                val t = item as? JsonObject ?: return@mapNotNull null
                val id = t.str("id")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
                BackgroundTaskSummary(
                    id = id,
                    title = t.str("title").orEmpty(),
                    role = t.str("role").orEmpty(),
                    status = t.str("status").orEmpty(),
                    kind = t.str("kind").orEmpty(),
                    summary = t.str("summary"),
                    activeTool = t.str("active_tool"),
                    steps = t.int("steps") ?: 0,
                    parentTaskId = t.str("parent_task_id"),
                    childSessionId = t.str("child_session_id"),
                    worktreePath = t.str("worktree_path"),
                    branch = t.str("branch"),
                    updatedAtMs = t.long("updated_at_ms") ?: 0L,
                    executionBackend = (t.str("execution_backend") ?: t.str("executionBackend"))?.trim()?.takeIf { it.isNotEmpty() },
                    resolvedModel = (t.str("resolved_model") ?: t.str("resolvedModel") ?: t.str("model"))?.trim()?.takeIf { it.isNotEmpty() },
                    reasoningEffort = (t.str("reasoning_effort") ?: t.str("reasoningEffort"))?.trim()?.takeIf { it.isNotEmpty() },
                    waitingForCoordinator = t.bool("waiting_for_coordinator") == true,
                    verifyCheckNumber = t.int("verify_check_number"),
                    assignment = TaskAssignment.decode(t["assignment"]),
                    claimedByNodeId = t.nonBlankExactStr("claimed_by_node_id"),
                    modelSource = t.nonBlankExactStr("model_source"),
                    view = t["view"]?.takeUnless { it is JsonNull },
                )
            }
        val queuedMessages = decodeQueuedMessages(obj["queued_messages"])
        val lastErrorDetail = (obj["last_error_detail"] as? JsonObject)
            ?.let { CanonicalErrorParser.parseFromJsonObject(it) }
        return ConversationRuntimeSnapshot(
            schemaVersion = obj.int("schema_version") ?: 1,
            conversationId = obj.str("conversation_id") ?: fallbackConversationId,
            revision = obj.long("revision") ?: 0L,
            phase = ConversationPhase.fromWire(obj.str("phase")),
            activeRunId = obj.str("active_run_id"),
            liveTurn = liveTurn,
            pendingInteractions = pending,
            queuedMessages = queuedMessages,
            control = control,
            backgroundTasks = backgroundTasks,
            lastError = obj.str("last_error"),
            lastErrorDetail = lastErrorDetail,
            updatedAtMs = obj.long("updated_at_ms") ?: 0L,
            handoff = (obj["handoff"] as? JsonObject)?.let {
                com.nola.data.remote.api.HandoffStatus.decode(it, fallbackConversationId)
            },
            follow = obj.str("follow"),
        )
    }

    internal fun decodeQueuedMessages(element: JsonElement?): List<QueuedMessageItem> =
        (element as? JsonArray).orEmpty().mapNotNull { item ->
            val q = item as? JsonObject ?: return@mapNotNull null
            val id = q.str("id")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            QueuedMessageItem(
                id = id,
                content = q.str("content").orEmpty(),
                mode = q.str("mode") ?: "queue",
                createdAtMs = q.long("created_at_ms") ?: 0L,
            )
        }

    internal fun decodeQueueResponse(element: JsonElement): ConversationQueueResponse {
        val obj = element as? JsonObject ?: JsonObject(emptyMap())
        val itemObj = obj["item"] as? JsonObject
        val item = itemObj?.let { q ->
            val id = q.str("id")?.takeIf { it.isNotBlank() } ?: return@let null
            QueuedMessageItem(
                id = id,
                content = q.str("content").orEmpty(),
                mode = q.str("mode") ?: "queue",
                createdAtMs = q.long("created_at_ms") ?: 0L,
            )
        }
        return ConversationQueueResponse(
            item = item,
            queuedMessages = decodeQueuedMessages(obj["queued_messages"]),
            cancelledActiveRun = obj.bool("cancelled_active") ?: obj.bool("cancelled_active_run") ?: false,
            removed = obj.bool("removed") ?: false,
        )
    }

    private fun JsonObject.str(key: String): String? =
        (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.contentOrNull

    private fun JsonObject.bool(key: String): Boolean? =
        (this[key] as? JsonPrimitive)?.booleanOrNull

    private fun JsonObject.int(key: String): Int? =
        (this[key] as? JsonPrimitive)?.intOrNull

    private fun JsonObject.long(key: String): Long? =
        (this[key] as? JsonPrimitive)?.longOrNull
}

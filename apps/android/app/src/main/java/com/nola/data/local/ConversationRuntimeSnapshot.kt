// SPDX-License-Identifier: Apache-2.0
package com.nola.data.local

import com.nola.core.CanonicalError
import com.nola.core.CanonicalErrorParser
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
    val permissionProfile: String = "workspace_auto",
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
    }
}

data class RuntimePendingInteraction(
    val kind: String,
    val requestId: String,
    val conversationId: String,
    val toolName: String? = null,
    val reason: String? = null,
    val question: String? = null,
    val options: List<String> = emptyList(),
    val expiresAtMs: Long? = null,
)

data class LiveTurnSnapshot(
    val runId: String,
    val model: String,
    val text: String,
    val reasoning: String,
    val startedAtMs: Long,
    val updatedAtMs: Long,
    val replyAttribution: ReplyAttribution? = null,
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
)

data class ConversationRuntimeSnapshot(
    val schemaVersion: Int,
    val conversationId: String,
    val revision: Long,
    val phase: ConversationPhase,
    val activeRunId: String?,
    val liveTurn: LiveTurnSnapshot?,
    val pendingInteractions: List<RuntimePendingInteraction>,
    val control: ConversationControlState,
    val backgroundTasks: List<BackgroundTaskSummary> = emptyList(),
    val lastError: String?,
    val lastErrorDetail: CanonicalError? = null,
    val updatedAtMs: Long,
) {
    /** FIFO-ordered pending permission approvals owned by this conversation. */
    fun pendingApprovals(): List<RuntimePendingInteraction> =
        pendingInteractions.filter { it.kind == "approval" }

    /** FIFO-ordered pending user questions owned by this conversation. */
    fun pendingQuestions(): List<RuntimePendingInteraction> =
        pendingInteractions.filter { it.kind == "user_question" }
}

internal object ConversationRuntimeSnapshotDecoder {
    fun decode(fallbackConversationId: String, element: JsonElement): ConversationRuntimeSnapshot {
        val obj = element as? JsonObject ?: JsonObject(emptyMap())
        val controlObj = obj["control"] as? JsonObject ?: JsonObject(emptyMap())
        val control = ConversationControlState(
            draftText = controlObj.str("draft_text").orEmpty(),
            activeToolsetIds = (controlObj["active_toolset_ids"] as? JsonArray).orEmpty().mapNotNull { (it as? JsonPrimitive)?.content },
            permissionProfile = controlObj.str("permission_profile") ?: "workspace_auto",
            planMode = controlObj.bool("plan_mode") ?: false,
            projectionCursor = controlObj.long("projection_cursor") ?: 0L,
            modelOverride = controlObj.str("model_override"),
            reasoningEffort = controlObj.str("reasoning_effort"),
            updatedAtMs = controlObj.long("updated_at_ms") ?: 0L,
        )
        val liveObj = obj["live_turn"] as? JsonObject
        val liveTurn = liveObj?.let {
            LiveTurnSnapshot(
                runId = it.str("run_id").orEmpty(),
                model = it.str("model").orEmpty(),
                text = it.str("text").orEmpty(),
                reasoning = it.str("reasoning").orEmpty(),
                startedAtMs = it.long("started_at_ms") ?: 0L,
                updatedAtMs = it.long("updated_at_ms") ?: 0L,
                replyAttribution = ReplyAttribution.parseOptionalFromMessageJson(
                    messageObj = it,
                    fallbackExecutionBackend = obj.str("execution_backend"),
                ),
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
                    toolName = p.str("tool_name"),
                    reason = p.str("reason"),
                    question = p.str("question"),
                    options = options,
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
                )
            }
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
            control = control,
            backgroundTasks = backgroundTasks,
            lastError = obj.str("last_error"),
            lastErrorDetail = lastErrorDetail,
            updatedAtMs = obj.long("updated_at_ms") ?: 0L,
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

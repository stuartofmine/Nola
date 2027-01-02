package com.nola.domain.projection

import com.nola.core.NolaJson
import com.nola.data.local.UiSurfaceRevisionRef
import com.nola.domain.model.ReplyAttribution
import kotlinx.serialization.json.*

/**
 * Android's typed read contract for the canonical conversation projection.
 * Unknown enum values and Part kinds fail at the boundary so the UI cannot silently infer state.
 */
data class ConversationProjectionV1(
    val contractVersion: Int,
    val conversationId: String,
    val revision: Long,
    val title: String,
    val messages: List<Message>,
    val activeRun: ActiveRun?,
    val contextUsage: ContextUsage,
    val surface: Surface = Surface(),
) {
    data class Message(
        val messageId: String,
        val role: Role,
        val state: MessageState,
        val revision: Long,
        val createdAtMs: Long,
        val parts: List<Part>,
        val replyAttribution: ReplyAttribution? = null,
        val attachmentPayload: String? = null,
        // Keep the original order and document text, including entries without a projected part.
        val attachmentRecords: List<JsonObject> = emptyList(),
        /** The question in pieces, with the experts that it names. */
        val expertMentions: JsonObject? = null,
    )

    enum class Role { User, Assistant, System }
    enum class MessageState { Pending, Running, Completed, Cancelled, Failed }
    enum class ActivityState { Pending, Running, WaitingForPermission, WaitingForInput, Completed, Sealed, Cancelled, Failed }

    sealed interface Part {
        val partId: String
        val revision: Long

        data class UiSurface(override val partId: String, override val revision: Long, val surface: UiSurfaceRevisionRef, val summary: String) : Part

        data class Text(override val partId: String, override val revision: Long, val markdown: String, val isFinal: Boolean, val review: TextReviewState? = null) : Part {
            val disclosedMarkdown: String get() = if (review == null || review == TextReviewState.Approved) markdown else ""
        }

        data class Reasoning(override val partId: String, override val revision: Long, val state: ActivityState, val summary: String?, val title: String = "") : Part

        data class Tool(
            override val partId: String, override val revision: Long, val toolCallId: String, val capabilityId: String,
            val state: ActivityState, val displayKey: String?,
            val input: JsonElement, val output: JsonElement?, val affectedResources: List<AffectedResource>,
            val title: String = "", val summary: String? = null, val origin: CapabilityOrigin = CapabilityOrigin(),
            val permission: ToolPermissionDisplay? = null, val outputPreview: String? = null,
            val artifacts: List<PartArtifact> = emptyList(),
            val startedAtMs: ULong? = null, val finishedAtMs: ULong? = null,
            val executionStage: String? = null,
        ) : Part

        data class Attachment(
            override val partId: String, override val revision: Long, val attachmentId: String, val name: String,
            val mimeType: String?, val uri: String, val operation: String? = null,
        ) : Part

        data class Error(
            override val partId: String, override val revision: Long, val code: String, val displayKey: String,
            val recoverable: Boolean, val message: String? = null,
        ) : Part
    }

    data class AffectedResource(val resourceType: String, val uri: String, val operation: String)
    data class ActiveRun(val runId: String, val assistantMessageId: String?, val state: ActivityState, val activePartId: String?, val displayKey: String?, val progress: Double?)

    data class ContextUsage(
        val usedTokens: Long, val windowTokens: Long, val promptTokenLimit: Long, val estimated: Boolean,
        val measuredAtRevision: Long, val measurement: JsonObject? = null, val promptCacheMeasurement: JsonObject? = null,
        val promptCacheDiagnostic: JsonObject? = null, val conversationCacheUsage: JsonObject? = null, val breakdown: JsonObject? = null,
    )

    data class Surface(
        val revision: Long = 0, val committedMessageIds: List<String> = emptyList(), val liveMessageId: String? = null,
        val currentActivityPartId: String? = null, val archivedActivityPartIds: List<String> = emptyList(),
        val showAssistantPlaceholder: Boolean = false,
    )
}

object ConversationProjectionV1Decoder {
    private const val CONTRACT_VERSION = 1
    private val MEASUREMENT_KEYS = setOf("request_id", "attempt_id", "context_generation")
    private val LIVE_MESSAGE_STATES = setOf(ConversationProjectionV1.MessageState.Pending, ConversationProjectionV1.MessageState.Running)
    private val TERMINAL_ACTIVITY_STATES = setOf(ConversationProjectionV1.ActivityState.Completed, ConversationProjectionV1.ActivityState.Sealed, ConversationProjectionV1.ActivityState.Cancelled, ConversationProjectionV1.ActivityState.Failed)

    fun decodeDisplayPart(value: JsonElement, messageId: String): ConversationProjectionV1.Part = decodePart(value, messageId)

    fun decode(value: JsonElement): ConversationProjectionV1 {
        val root = value.requiredObject("conversation projection")
        val version = root.requiredLong("contract_version").toInt()
        require(version == CONTRACT_VERSION) { "Unsupported conversation projection contract version: $version" }
        val messages = root.requiredArray("messages").map(::decodeMessage)
        val conversationId = root.requiredString("conversation_id")
        require(messages.flatMap { it.parts }.filterIsInstance<ConversationProjectionV1.Part.UiSurface>().all { it.surface.identity.owner.conversation_id == conversationId }) { "UI surface conversation mismatch" }
        val activeRun = root.optionalObject("active_run")?.let(::decodeActiveRun)
        val revision = root.requiredLong("revision")
        return ConversationProjectionV1(
            contractVersion = version, conversationId = conversationId, revision = revision, title = root.requiredString("title"),
            messages = messages, activeRun = activeRun, contextUsage = decodeContextUsage(root.requiredObject("context_usage")),
            surface = root.optionalObject("surface")?.let(::decodeSurface) ?: deriveSurface(revision, messages, activeRun),
        )
    }

    fun decodeWindow(value: JsonElement): ConversationProjectionWindowV1 {
        val root = value.requiredObject("conversation projection window")
        return ConversationProjectionWindowV1(
            projection = decode(root.getValue("projection")), eventSequence = root.requiredLong("event_sequence"),
            totalMessageCount = root.requiredLong("total_message_count"), beforeOrdinal = root.optionalLong("before_ordinal"),
            hasMore = root.requiredBoolean("has_more"),
            assistantJournalHeads = root["assistant_journal_heads"]?.jsonArray?.map { it.jsonObject }.orEmpty(),
        )
    }

    private fun decodeMessage(value: JsonElement): ConversationProjectionV1.Message {
        val obj = value.requiredObject("conversation message")
        val messageId = obj.requiredString("message_id")
        return ConversationProjectionV1.Message(
            messageId = messageId,
            role = when (val role = obj.requiredString("role")) {
                "user" -> ConversationProjectionV1.Role.User
                "assistant" -> ConversationProjectionV1.Role.Assistant
                "system" -> ConversationProjectionV1.Role.System
                else -> error("Unknown conversation message role: $role")
            },
            state = decodeMessageState(obj.requiredString("state")), revision = obj.requiredLong("revision"),
            createdAtMs = obj.requiredLong("created_at_ms"), parts = obj.requiredArray("parts").map { decodePart(it, messageId) },
            replyAttribution = ReplyAttribution.parseOptionalFromMessageJson(obj), attachmentPayload = obj.optionalString("attachment_payload"),
            attachmentRecords = if (obj["role"] == JsonPrimitive("user"))
                (obj["attachments"] as? JsonArray).orEmpty().map { it.jsonObject } else emptyList(),
            expertMentions = obj["expert_mentions"] as? JsonObject,
        )
    }

    private fun decodeUiSurfaceRef(part: JsonObject, messageId: String): UiSurfaceRevisionRef {
        val ref = NolaJson.Default.decodeFromString(UiSurfaceRevisionRef.serializer(), part.getValue("surface").toString())
        val o = ref.identity.owner
        require(ref.revision > 0 && ref.identity.generation > 0 && o.message_id == messageId)
        require(listOf(o.authority_id, o.conversation_id, o.participant_id, o.context_id, o.originating_run_id, o.message_id, o.part_id, ref.identity.surface_id).all { it.isNotBlank() })
        return ref
    }

    private fun decodePart(value: JsonElement, messageId: String): ConversationProjectionV1.Part {
        val part = value.requiredObject("conversation Part")
        val partId = part.requiredString("part_id")
        val revision = part.requiredLong("revision")
        return when (val kind = part.requiredString("kind")) {
            "text" -> {
                ConversationProjectionV1.Part.Text(partId, revision, part.requiredString("markdown"), part.requiredBoolean("is_final"), PublicPartSemanticsDecoder.review(part["review"]))
                    .also { require(it.markdown == it.disclosedMarkdown) { "Withheld review cannot carry public text" } }
            }
            "reasoning" -> {
                ConversationProjectionV1.Part.Reasoning(partId, revision, decodeActivityState(part.requiredString("state")), part.optionalString("summary"), part.requiredString("title"))
            }
            "ui_surface" -> {
                ConversationProjectionV1.Part.UiSurface(partId, revision, decodeUiSurfaceRef(part, messageId), part.requiredString("summary"))
            }
            "tool" -> {
                val capabilityId = part.requiredString("capability_id")
                require(capabilityId.isNotBlank()) { "Tool Part $partId has an empty capability_id" }
                ConversationProjectionV1.Part.Tool(
                    partId = partId, revision = revision, toolCallId = part.requiredString("tool_call_id"), capabilityId = capabilityId,
                    state = decodeActivityState(part.requiredString("state")), displayKey = part.optionalString("display_key"),
                    input = part.getValue("input"), output = part["output"],
                    affectedResources = part.requiredArray("affected_resources").map { r ->
                        val item = r.requiredObject("affected resource")
                        ConversationProjectionV1.AffectedResource(item.requiredString("resource_type"), item.requiredString("uri"), item.requiredString("operation"))
                    },
                    title = part.requiredString("title"), summary = part.optionalString("summary"),
                    origin = PublicPartSemanticsDecoder.origin(part.getValue("origin")),
                    permission = PublicPartSemanticsDecoder.permission(part["permission"]),
                    executionStage = part.toolExecutionStage(),
                    outputPreview = part.optionalString("output_preview"),
                    artifacts = part.requiredArray("artifacts").map(PublicPartSemanticsDecoder::artifact),
                    startedAtMs = PublicPartSemanticsDecoder.unsigned(part["started_at_ms"]),
                    finishedAtMs = PublicPartSemanticsDecoder.unsigned(part["finished_at_ms"]),
                )
            }
            "attachment" -> {
                ConversationProjectionV1.Part.Attachment(partId, revision, part.requiredString("attachment_id"), part.requiredString("name"),
                    part.optionalString("mime_type"), part.requiredString("uri"), part.optionalString("operation"))
            }
            "error" -> ConversationProjectionV1.Part.Error(
                partId, revision, part.requiredString("code"), part.requiredString("display_key"), part.requiredBoolean("recoverable"), part.optionalString("message"),
            )
            else -> error("Unknown conversation Part kind: $kind")
        }
    }

    private fun decodeActiveRun(v: JsonObject) = ConversationProjectionV1.ActiveRun(
        v.requiredString("run_id"), v.optionalString("assistant_message_id"), decodeActivityState(v.requiredString("state")), v.optionalString("active_part_id"),
        v.optionalString("display_key"), v.optionalDouble("progress"),
    )

    fun decodeContextUsage(v: JsonObject) = ConversationProjectionV1.ContextUsage(
        usedTokens = v.requiredLong("used_tokens"), windowTokens = v.requiredLong("context_window_tokens"),
        promptTokenLimit = v.requiredLong("prompt_token_limit"), estimated = v.requiredBoolean("estimated"),
        measuredAtRevision = v.requiredLong("measured_at_revision"), measurement = contextMeasurement(v["measurement"]),
        promptCacheMeasurement = contextMeasurement(v["prompt_cache_measurement"]),
        promptCacheDiagnostic = v["prompt_cache_diagnostic"]?.takeUnless { it == JsonNull }?.jsonObject?.also {
            require(v["prompt_cache_measurement"] != null && v["prompt_cache_measurement"] != JsonNull) { "Cache diagnostic has no source request" }
        },
        conversationCacheUsage = v["conversation_cache_usage"]?.takeUnless { it == JsonNull }?.jsonObject,
        breakdown = v["context_breakdown"]?.takeUnless { it == JsonNull }?.jsonObject,
    )

    private fun contextMeasurement(v: JsonElement?): JsonObject? = v?.takeUnless { it == JsonNull }?.jsonObject?.also {
        require(it.keys == MEASUREMENT_KEYS && it.requiredString("request_id").isNotBlank() && it.optionalString("attempt_id")?.isBlank() != true)
    }

    private fun decodeSurface(v: JsonObject) = ConversationProjectionV1.Surface(
        v.requiredLong("revision"), v.requiredArray("committed_message_ids").map { it.jsonPrimitive.content },
        v.optionalString("live_message_id"), v.optionalString("current_activity_part_id"),
        v.requiredArray("archived_activity_part_ids").map { it.jsonPrimitive.content }, v.requiredBoolean("show_assistant_placeholder"),
    )

    private fun deriveSurface(revision: Long, messages: List<ConversationProjectionV1.Message>, activeRun: ConversationProjectionV1.ActiveRun?): ConversationProjectionV1.Surface {
        val liveMessage = messages.lastOrNull { it.role == ConversationProjectionV1.Role.Assistant && it.state in LIVE_MESSAGE_STATES }
        val archivedActivityIds = messages.flatMap { m ->
            m.parts.mapNotNull { p ->
                val state = when (p) {
                    is ConversationProjectionV1.Part.Reasoning -> p.state
                    is ConversationProjectionV1.Part.Tool -> p.state
                    else -> null
                }
                p.partId.takeIf { state in TERMINAL_ACTIVITY_STATES }
            }
        }
        return ConversationProjectionV1.Surface(
            revision = revision, committedMessageIds = messages.filterNot { it.messageId == liveMessage?.messageId }.map { it.messageId },
            liveMessageId = liveMessage?.messageId, currentActivityPartId = activeRun?.activePartId, archivedActivityPartIds = archivedActivityIds,
            showAssistantPlaceholder = liveMessage?.parts?.none { it is ConversationProjectionV1.Part.Text && it.disclosedMarkdown.isNotBlank() } == true,
        )
    }

    private fun decodeMessageState(value: String) = when (value) {
        "pending" -> ConversationProjectionV1.MessageState.Pending
        "running" -> ConversationProjectionV1.MessageState.Running
        "completed" -> ConversationProjectionV1.MessageState.Completed
        "cancelled" -> ConversationProjectionV1.MessageState.Cancelled
        "failed" -> ConversationProjectionV1.MessageState.Failed
        else -> error("Unknown conversation message state: $value")
    }

    private fun decodeActivityState(value: String) = when (value) {
        "pending" -> ConversationProjectionV1.ActivityState.Pending
        "running" -> ConversationProjectionV1.ActivityState.Running
        "waiting_for_permission" -> ConversationProjectionV1.ActivityState.WaitingForPermission
        "waiting_for_input" -> ConversationProjectionV1.ActivityState.WaitingForInput
        "completed" -> ConversationProjectionV1.ActivityState.Completed
        "sealed" -> ConversationProjectionV1.ActivityState.Sealed
        "cancelled" -> ConversationProjectionV1.ActivityState.Cancelled
        "failed" -> ConversationProjectionV1.ActivityState.Failed
        else -> error("Unknown conversation activity state: $value")
    }
}

data class ConversationProjectionWindowV1(
    val projection: ConversationProjectionV1, val eventSequence: Long, val totalMessageCount: Long,
    val beforeOrdinal: Long?, val hasMore: Boolean, val assistantJournalHeads: List<JsonObject> = emptyList(),
)

private fun JsonElement.requiredObject(label: String): JsonObject = this as? JsonObject ?: error("$label must be an object")
private fun JsonObject.required(key: String): JsonElement = this[key]?.takeUnless { it is JsonNull } ?: error("Missing required field: $key")
private fun JsonObject.optional(key: String): JsonElement? = this[key]?.takeUnless { it is JsonNull }
private fun JsonObject.requiredObject(key: String): JsonObject = required(key).jsonObject
private fun JsonObject.optionalObject(key: String): JsonObject? = optional(key)?.jsonObject
private fun JsonObject.requiredArray(key: String): JsonArray = required(key).jsonArray
private fun JsonObject.requiredString(key: String): String = required(key).jsonPrimitive.let { require(it.isString) { "$key must be a string" }; it.content }
// This optional label hint is inline in journal records and plain text in
// public conversation projections. A missing or newer hint cannot hide a turn.
private fun JsonObject.toolExecutionStage(): String? {
    val stage = this["execution_stage"]
    val value = if (stage is JsonObject && stage["kind"] == JsonPrimitive("inline")) stage["value"] else stage
    return (value as? JsonPrimitive)?.takeIf { it.isString }?.content?.takeIf { it.isNotBlank() }
}

private fun JsonObject.optionalString(key: String): String? = optional(key)?.jsonPrimitive?.let { require(it.isString) { "$key must be a string" }; it.content }
private fun JsonObject.requiredLong(key: String): Long = required(key).jsonPrimitive.long
private fun JsonObject.optionalLong(key: String): Long? = optional(key)?.jsonPrimitive?.long
private fun JsonObject.optionalDouble(key: String): Double? = optional(key)?.jsonPrimitive?.double
private fun JsonObject.requiredBoolean(key: String): Boolean = required(key).jsonPrimitive.boolean

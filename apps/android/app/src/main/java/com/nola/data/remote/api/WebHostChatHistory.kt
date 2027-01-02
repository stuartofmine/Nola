// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.remote.api

import com.nola.data.remote.sse.SseEvent
import com.nola.domain.projection.ConversationProjectionV1.Part.Attachment
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.model.ReplyAttribution
import com.nola.domain.model.ReplyProgress
import com.nola.domain.model.encodeAgentTraceProjectionForMeta
import com.nola.domain.model.encodeHostToolEventsForMeta
import kotlinx.serialization.json.*

/** The title and its owner both come from the paired Host, never from the composer. */
data class HostHistoryTitle(val text: String, val firstMessageId: String)

data class WebHostChatHistory(
    val messages: List<ConversationMessage>,
    val active: Boolean,
    val pending: List<SseEvent>,
    val surfaces: List<JsonObject>,
    val planMode: Boolean? = null,
    val runId: String? = null,
    val liveText: String? = null,
    val liveReasoning: String? = null,
    val liveTools: List<HostAgentToolEvent>? = null,
    val executionBackend: String? = null,
    val replyProgress: ReplyProgress? = null,
    /** What to ask from next time. A Host of an earlier version does not send it. */
    val follow: String? = null,
    val eventCount: Long? = null,
    val title: HostHistoryTitle? = null,
) {
    /** The stored messages read with [earlier] are still those of this answer. */
    fun continues(earlier: WebHostChatHistory): Boolean = active && earlier.active && follow != null &&
        runId == earlier.runId && eventCount != null && eventCount == earlier.eventCount
}

private fun decodeHostTools(calls: JsonArray): List<HostAgentToolEvent> =
    calls.mapNotNull { item ->
        val tool = item as? JsonObject ?: return@mapNotNull null
        val id = (tool["callId"] ?: tool["call_id"] ?: tool["id"])?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
        val ok = tool["ok"]?.jsonPrimitive?.booleanOrNull
        HostAgentToolEvent(id = id, toolName = (tool["name"] ?: tool["tool"])?.jsonPrimitive?.contentOrNull.orEmpty(),
            argsPreview = tool["arguments"]?.takeUnless { it is JsonNull }?.toString().orEmpty(),
            error = ok == false || tool["is_error"] == JsonPrimitive(true),
            status = when {
                tool["cancelled"] == JsonPrimitive(true) -> "cancelled"
                ok == true -> "done"
                ok == false -> "error"
                else -> tool["status"]?.jsonPrimitive?.contentOrNull ?: "unknown"
            },
            resultSummary = tool["summary"]?.jsonPrimitive?.contentOrNull)
    }.distinctBy { it.id }

internal fun decodeWebHostChatHistory(
    localId: String, remoteId: String, hostId: String, progress: JsonObject, envelope: JsonObject,
): WebHostChatHistory {
    val live = decodeWebHostProgress(remoteId, hostId, progress)
    require(envelope["source_host_id"] == JsonPrimitive(hostId))
    val history = envelope.getValue("result").jsonObject
    require(history["conversationId"] == JsonPrimitive(remoteId))
    val rows = history.getValue("messages").jsonArray.map { it.jsonObject }
    val messages = rows.mapNotNull { row ->
        val rawRole = (row["role"] as? JsonPrimitive)?.contentOrNull ?: return@mapNotNull null
        val role = ChatRole.entries.firstOrNull { it.name.equals(rawRole, ignoreCase = true) }
            ?: return@mapNotNull null
        val tools = (row["toolCalls"] as? JsonArray)?.let(::decodeHostTools).orEmpty()
        val complete = role == ChatRole.assistant && row["status"] == JsonPrimitive("completed") &&
            row["cancelled"] != JsonPrimitive(true)
        val messageId = row.getValue("id").jsonPrimitive.content
        val files = (row["attachments"] as? JsonArray).orEmpty()
        val attachments = if (role != ChatRole.user) emptyList() else {
            files.mapIndexedNotNull { index, item ->
                val file = item as? JsonObject ?: return@mapIndexedNotNull null
                fun field(key: String) = (file[key] as? JsonPrimitive)?.contentOrNull?.takeIf(String::isNotBlank)
                val id = field("resourceId") ?: return@mapIndexedNotNull null
                Attachment(
                    partId = if (index == 0) "$messageId:attachment" else "$messageId:attachment:$index",
                    revision = 1, attachmentId = id,
                    name = field("name") ?: field("filename") ?: return@mapIndexedNotNull null,
                    mimeType = field("mimeType"), uri = field("url") ?: return@mapIndexedNotNull null,
                )
            }
        }
        val meta = buildMap {
            if (role == ChatRole.user && (files.size != attachments.size ||
                    (files.isEmpty() && !row["attachment_payload"]?.jsonPrimitive?.contentOrNull.isNullOrBlank()))) {
                put("nola.attachmentIncomplete", "true")
            }
            if (role == ChatRole.user) {
                put("nola.attachmentHost", hostId)
                envelope["source_store_epoch"]?.jsonPrimitive?.contentOrNull?.let { put("nola.attachmentEpoch", it) }
            }
            put("nola.v2Seq", row.getValue("seq").jsonPrimitive.long.toString())
            putAll(encodeAgentTraceProjectionForMeta(row["reasoning"]?.jsonPrimitive?.contentOrNull.orEmpty(), null))
            putAll(encodeHostToolEventsForMeta(tools).orEmpty())
        }
        val text = (row["content"] as? JsonPrimitive)?.contentOrNull.orEmpty()
        val run = (row["run_id"] as? JsonPrimitive)?.takeIf { it.isString && role == ChatRole.assistant }
            ?.content?.takeIf { it.isNotBlank() }
        ConversationMessage(
            id = messageId, conversationId = localId, canonicalParts = attachments,
            role = role,
            text = text, expertMentions = row["expert_mentions"] as? JsonObject, createdAt = row.getValue("createdAtMs").jsonPrimitive.long, meta = meta,
            replyAttribution = ReplyAttribution.parseOptionalFromMessageJson(row),
            replyProgress = if (complete) ReplyProgress.decode(row["reply_progress"]) else null,
            replyOwnerId = run?.let { "$it:assistant" },
        )
    }.let { raw ->
        // Deduplicate by message id (keeping latest) so LazyColumn never crashes on duplicate keys.
        val byId = LinkedHashMap<String, ConversationMessage>(raw.size)
        for (msg in raw) byId[msg.id] = msg
        // A persisted Host event may use msg-{seq} where the live reply used
        // {run}:assistant. Reuse the row only for an unambiguous Run.
        val owners = byId.values.groupingBy { it.presentationId }.eachCount()
        byId.values.map { message ->
            val owner = message.replyOwnerId
            if (owner == null || (owners[owner] == 1 && owner !in byId)) message
            else message.copy(replyOwnerId = null)
        }
    }
    val rawSurfaces = rows.flatMap { (it["uiSurfaces"] as? JsonArray).orEmpty().mapNotNull { item -> item as? JsonObject } }
    return live.copy(messages = messages, surfaces = deduplicateWebHostUiSurfaces(rawSurfaces))
}

/** The part of a chat that moves with a reply. It has no stored messages. */
internal fun decodeWebHostProgress(remoteId: String, hostId: String, progress: JsonObject): WebHostChatHistory {
    require(progress["source_host_id"] == JsonPrimitive(hostId) && progress["conversationId"] == JsonPrimitive(remoteId))
    val pending = buildList {
        (progress["pendingPermission"] as? JsonObject)?.let {
            add(SseEvent.V2PermissionRequested(it.getValue("requestId").jsonPrimitive.content,
                it.getValue("tool").jsonPrimitive.content, it["reason"]?.jsonPrimitive?.contentOrNull.orEmpty(), it["arguments"],
                it["safe_review_text"]?.jsonPrimitive?.contentOrNull,
                allowSessionGrant = it["allow_session_grant"]?.jsonPrimitive?.contentOrNull == "true",
                suggestedPrefix = it["suggested_prefix"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf { prefix -> prefix.isNotEmpty() },
                riskLevel = it["risk_level"]?.jsonPrimitive?.contentOrNull,
                targetPreview = it["target_preview"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf { text -> text.isNotEmpty() }))
        }
        (progress["pendingQuestion"] as? JsonObject)?.let {
            add(SseEvent.V2UserQuestion(it.getValue("requestId").jsonPrimitive.content,
                it.getValue("question").jsonPrimitive.content, (it["options"] as? JsonArray).orEmpty().map { option -> option.jsonPrimitive.content }))
        }
    }
    val planMode = (progress["planMode"] as? JsonPrimitive)?.booleanOrNull
        ?: (progress["plan_mode"] as? JsonPrimitive)?.booleanOrNull
        ?: ((progress["control"] as? JsonObject)?.get("plan_mode") as? JsonPrimitive)?.booleanOrNull
        ?: ((progress["control"] as? JsonObject)?.get("planMode") as? JsonPrimitive)?.booleanOrNull
    return WebHostChatHistory(
        emptyList(),
        progress.getValue("active").jsonPrimitive.boolean,
        pending,
        emptyList(),
        planMode,
        (progress["run_id"] as? JsonPrimitive)?.contentOrNull?.takeIf(String::isNotBlank),
        (progress["text"] as? JsonPrimitive)?.contentOrNull,
        (progress["reasoning"] as? JsonPrimitive)?.contentOrNull,
        (progress["toolCalls"] as? JsonArray)?.let(::decodeHostTools),
        replyProgress = ReplyProgress.decode(progress["reply_progress"]),
        follow = (progress["follow"] as? JsonPrimitive)?.contentOrNull?.takeIf(String::isNotBlank),
        eventCount = (progress["eventCount"] as? JsonPrimitive)?.longOrNull,
    )
}

internal fun deduplicateWebHostUiSurfaces(surfaces: List<JsonObject>): List<JsonObject> {
    val byId = LinkedHashMap<String, Pair<Int, JsonObject>>()
    val unnamed = mutableListOf<Pair<Int, JsonObject>>()
    surfaces.forEachIndexed { index, snapshot ->
        val surfaceId = uiSurfaceId(snapshot)
        if (surfaceId == null) {
            if (!isDeletedUiSurface(snapshot)) unnamed += index to snapshot
            return@forEachIndexed
        }
        val existing = byId[surfaceId]
        if (existing == null || shouldReplaceUiSurface(existing.second, snapshot)) {
            byId[surfaceId] = index to snapshot
        }
    }
    return (byId.values.filterNot { isDeletedUiSurface(it.second) } + unnamed)
        .sortedBy { it.first }
        .map { it.second }
}

private fun uiSurfaceId(snapshot: JsonObject): String? =
    (snapshot["surface_id"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
        ?: ((snapshot["identity"] as? JsonObject)?.get("surface_id") as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }

private fun uiSurfaceGeneration(snapshot: JsonObject): Long? =
    ((snapshot["identity"] as? JsonObject)?.get("generation") as? JsonPrimitive)?.longOrNull
        ?: (snapshot["generation"] as? JsonPrimitive)?.longOrNull

private fun uiSurfaceRevision(snapshot: JsonObject): Long? =
    (snapshot["revision"] as? JsonPrimitive)?.longOrNull

private fun isDeletedUiSurface(snapshot: JsonObject): Boolean =
    (snapshot["phase"] as? JsonPrimitive)?.contentOrNull?.equals("deleted", ignoreCase = true) == true

private fun shouldReplaceUiSurface(existing: JsonObject, candidate: JsonObject): Boolean {
    val existingGen = uiSurfaceGeneration(existing)
    val candidateGen = uiSurfaceGeneration(candidate)
    if (existingGen != null && candidateGen != null && candidateGen != existingGen) {
        return candidateGen > existingGen
    }
    val existingRev = uiSurfaceRevision(existing)
    val candidateRev = uiSurfaceRevision(candidate)
    return when {
        existingRev != null && candidateRev != null -> candidateRev >= existingRev
        candidateRev != null -> true
        existingRev != null -> false
        else -> true
    }
}

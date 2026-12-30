// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.remote.api

import com.nola.data.local.LiveChat
import com.nola.llm.provider.WebAgentProvider
import java.util.UUID
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.serialization.json.*

internal data class ComputerConversation(
    val id: String, val title: String, val updatedAt: Long, val locked: Boolean,
    val bot: String, val project: String, val pinned: Boolean, val archived: Boolean,
    val live: LiveChat? = null,
) {
    fun matches(query: String): Boolean = query.isBlank() || title.contains(query, true) ||
        bot.contains(query, true) || project.contains(query, true) || id.contains(query, true)
}

internal data class ComputerConversationPage(
    val conversations: List<ComputerConversation>,
    val nextOffset: Int?,
    val hostName: String?,
    val storeEpoch: String?,
)
data class HandoffStatus(val active: Boolean, val owned: Boolean, val ttlMs: Long, val expiresAtMs: Long) {
    companion object {
        fun decode(raw: JsonObject, conversationId: String): HandoffStatus {
            require(raw["conversation_id"] == JsonPrimitive(conversationId))
            return HandoffStatus(
                raw.getValue("active").jsonPrimitive.boolean, raw.getValue("owned").jsonPrimitive.boolean,
                raw.getValue("ttl_ms").jsonPrimitive.long, raw.getValue("expires_at_ms").jsonPrimitive.long,
            ).also { require(!it.owned || it.active && it.ttlMs > 0) }
        }
    }
}

internal fun decodeComputerConversations(raw: JsonObject, hostId: String, offset: Int): ComputerConversationPage {
    require(hostId.isNotBlank() && raw["source_host_id"] == JsonPrimitive(hostId))
    val result = raw.getValue("result").jsonObject
    val source = result["source_host_id"]
    require(source == null || source == JsonPrimitive(hostId))
    fun JsonObject.epoch(): String? = get("source_store_epoch")?.let {
        require(it is JsonPrimitive && it.isString && it.content.isNotBlank())
        it.content
    }
    val epoch = result.epoch()
    val envelopeEpoch = raw.epoch()
    require(epoch == null || envelopeEpoch == null || epoch == envelopeEpoch)
    val hostName = (result["host_name"] as? JsonPrimitive)?.takeIf { it.isString }
        ?.content?.trim()?.takeIf(String::isNotEmpty)
    val rows = result.getValue("conversations").jsonArray
    val conversations = rows.mapNotNull { row ->
        val fields = row as? JsonObject ?: return@mapNotNull null
        fun label(key: String) = (fields[key] as? JsonPrimitive)?.takeIf { it.isString }
            ?.contentOrNull?.trim()?.takeIf { it.isNotEmpty() }
        val id = ((fields["conversationId"] ?: fields["id"]) as? JsonPrimitive)?.takeIf { it.isString }?.content
            ?.takeIf { it.isNotBlank() && it == it.trim() && it != "." && it != ".." &&
                '/' !in it && '\\' !in it && it.none(Char::isISOControl) }
            ?: return@mapNotNull null
        val lock = fields["handoff"] as? JsonObject
        ComputerConversation(
            id = id,
            title = label("title").orEmpty(),
            updatedAt = (fields["updated_at_ms"] as? JsonPrimitive)?.longOrNull?.takeIf { it > 0 }
                ?: (fields["created_at_ms"] as? JsonPrimitive)?.longOrNull ?: 0L,
            locked = lock?.get("active") == JsonPrimitive(true),
            bot = label("botName") ?: label("bot_name").orEmpty(),
            // Older hosts can return raw paths and message previews. Neither belongs in this picker.
            project = label("workspace_display_name").orEmpty().trimEnd('/', '\\')
                .substringAfterLast('/').substringAfterLast('\\'),
            pinned = fields["isPinned"] == JsonPrimitive(true),
            archived = fields["isArchived"] == JsonPrimitive(true),
            live = (fields["live"] as? JsonObject)?.let(LiveChat::decode),
        )
    }.distinctBy { it.id }
    // Advance past the raw page, not the filtered or de-duplicated presentation.
    val next = if (result["has_more"] == JsonPrimitive(true) && rows.isNotEmpty())
        (offset + rows.size).takeIf { it > offset } else null
    return ComputerConversationPage(conversations, next, hostName, epoch ?: envelopeEpoch)
}

// Never serialize this object. The request header belongs to a single authenticated
// connection and a single conversation. It must not be included in a request digest.
internal class HandoffLease(
    val host: WebAgentProvider.Config,
    val conversation: String,
    val elapsedNanos: () -> Long,
    val storeEpoch: String? = null,
) {
    val key = UUID.randomUUID().toString()
    private val path = "chat/conversations/" + encodeUrlSegment(conversation)
    val invalidated = MutableStateFlow(false)
    @Volatile private var deadline = 0L

    fun matches(address: String, token: String, pin: String, route: String): Boolean =
        host.hostBaseUrl == address && host.token == token && host.pinnedCertificateSha256 == pin &&
            (route == path || route.startsWith("$path/") || route.startsWith("$path?"))

    fun accepted(status: HandoffStatus, started: Long) {
        require(status.active && status.owned && !invalidated.value)
        deadline = started + status.ttlMs.coerceAtMost(60_000) * 1_000_000L
        require(valid())
    }

    fun remainingMs(): Long = if (deadline == 0L || invalidated.value) 0L
        else ((deadline - elapsedNanos()) / 1_000_000L).coerceAtLeast(0L)

    fun valid(): Boolean = remainingMs() > 0
    fun unconfirmed(): Boolean = !invalidated.value && deadline == 0L
}

internal data class TranscriptPage(val title: String, val revision: Long, val text: String, val next: Long?) {
    companion object {
        fun decode(raw: JsonObject, id: String, offset: Long, revision: Long?): TranscriptPage {
            require(raw["conversation_id"] == JsonPrimitive(id))
            val rev = raw.getValue("revision").jsonPrimitive.long
            require(revision == null || revision == rev)
            val text = raw.getValue("text").jsonPrimitive.also { require(it.isString) }.content
            val more = raw.getValue("has_more").jsonPrimitive.boolean
            val next = if (more) raw.getValue("next_offset").jsonPrimitive.long.also {
                require(it > offset && text.isNotEmpty())
            } else null
            return TranscriptPage(raw["title"]?.jsonPrimitive?.contentOrNull.orEmpty(), rev, text, next)
        }
    }
}

internal fun decodeSideAnswer(raw: JsonObject, owner: String): String {
    require(raw["conversation_id"] == JsonPrimitive(owner))
    return raw.getValue("answer").jsonPrimitive.also { require(it.isString) }.content.also { require(it.isNotBlank()) }
}

internal fun decodePromotedSideConversation(raw: JsonObject): String {
    return raw.getValue("conversation_id").jsonPrimitive.also { require(it.isString) }.content.also { require(it.isNotBlank()) }
}

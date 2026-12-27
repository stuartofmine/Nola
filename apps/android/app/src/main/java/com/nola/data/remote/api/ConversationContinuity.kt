// SPDX-License-Identifier: Apache-2.0
package com.nola.data.remote.api

import com.nola.llm.provider.WebAgentProvider
import java.util.UUID
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.serialization.json.*

internal data class ComputerConversation(val id: String, val title: String, val updatedAt: Long, val locked: Boolean)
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

internal fun decodeComputerConversations(raw: JsonObject, hostId: String): List<ComputerConversation> {
    require(hostId.isNotBlank() && raw["source_host_id"] == JsonPrimitive(hostId))
    val result = raw.getValue("result").jsonObject
    return result.getValue("conversations").jsonArray.mapNotNull { row ->
        val fields = row.jsonObject
        val id = (fields["conversationId"] ?: fields["id"])?.jsonPrimitive?.contentOrNull
            ?.takeIf { it.isNotBlank() && it != "." && it != ".." && '/' !in it && '\\' !in it && it.none(Char::isISOControl) }
            ?: return@mapNotNull null
        ComputerConversation(
            id, fields["title"]?.jsonPrimitive?.contentOrNull.orEmpty(),
            fields["updated_at_ms"]?.jsonPrimitive?.longOrNull ?: 0L,
            (fields["handoff"] as? JsonObject)?.get("active") == JsonPrimitive(true),
        )
    }.distinctBy { it.id }
}

// Never serialize this object. The request header belongs to a single authenticated
// connection and a single conversation. It must not be included in a request digest.
internal class HandoffLease(
    val host: WebAgentProvider.Config,
    val conversation: String,
    val elapsedNanos: () -> Long,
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

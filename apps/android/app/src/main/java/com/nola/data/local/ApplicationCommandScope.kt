package com.nola.data.local

import kotlinx.serialization.json.*

/** Serialization ownership only; this does not authorize or route a command. */
internal sealed interface ApplicationCommandScope {
    data object Global : ApplicationCommandScope
    data class Conversation(val id: String) : ApplicationCommandScope
    data class Owners(val ids: Set<String>) : ApplicationCommandScope
    // Snapshot pins protect immutable journal reads; they cannot execute a Run.
    data class JournalSnapshot(val conversationId: String) : ApplicationCommandScope

    fun conflicts(other: ApplicationCommandScope): Boolean = when {
        this == Global || other == Global -> true
        this is Owners && other is Owners -> ids.any { it in other.ids }
        this is Owners && other is Conversation -> other.id in ids
        this is Conversation && other is Owners -> id in other.ids
        else -> this == other
    }

    companion object {
        fun command(command: JsonObject, resolveRun: (String) -> String? = { null }): ApplicationCommandScope {
            val type = command.text("type") ?: return Global
            val paths = CoreCommandContract.ownerPaths[type] ?: return Global
            val raw = paths.firstNotNullOfOrNull { ApplicationCommandEffect.field(command, it) } ?: return Global
            val id = requireNotNull(raw.identifier()) { "Command $type has no validated canonical conversation owner" }
            return when (type) {
                in CoreCommandContract.runOwners -> Conversation(requireNotNull(resolveRun(id)))
                in CoreCommandContract.snapshotOwners -> JournalSnapshot(id)
                else -> Conversation(id)
            }
        }

        fun envelope(envelope: JsonObject, resolveRun: (String) -> String? = { null }): ApplicationCommandScope {
            val wire = envelope["command"] as? JsonObject ?: return Global
            val args = wire["arguments"] as? JsonObject ?: return Global
            return command(JsonObject(args + ("type" to (wire["type"] ?: JsonNull))), resolveRun)
        }

        private fun JsonObject.text(key: String): String? = this[key]?.identifier()

        private fun JsonElement.identifier(): String? = (this as? JsonPrimitive)
            ?.takeIf { it.isString }?.content?.takeIf {
                it.isNotBlank() && it.length <= 512 && it.trim() == it && it.none(Char::isISOControl)
            }
    }
}

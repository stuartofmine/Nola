// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.domain.model

import com.nola.data.local.CorePresentationPolicy
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.longOrNull

/**
 * Which part of the list a conversation belongs to. Core decides: pinned and
 * archived exclude each other, and a new message takes a chat out of the archive.
 */
data class ConversationShelf(
    val pinned: Boolean = false, val archived: Boolean = false,
    /** Automatic archiving counts from here. */
    val idleSinceMs: Long = 0L,
) {
    fun isFiled(days: Int, active: Boolean, nowMs: Long = System.currentTimeMillis()): Boolean =
        !pinned && (archived || CorePresentationPolicy.isAutoArchived(days, pinned, active, idleSinceMs, nowMs))

    data class Change(val field: String, val on: Boolean) {
        companion object {
            fun pinned(on: Boolean) = Change("isPinned", on)
            fun archived(on: Boolean) = Change("isArchived", on)
        }
    }

    companion object {
        fun read(row: JsonObject, fallbackMs: Long): ConversationShelf {
            fun flag(name: String) = (row[name] as? JsonPrimitive)?.booleanOrNull ?: false
            return ConversationShelf(flag("isPinned"), flag("isArchived"), (row["idleSinceMs"] as? JsonPrimitive)?.longOrNull ?: fallbackMs)
        }
    }
}

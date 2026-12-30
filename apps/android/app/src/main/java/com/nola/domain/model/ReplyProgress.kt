// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.domain.model

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.intOrNull

/** Core offsets refer to the accompanying cumulative strings. Never split
 * a surrogate pair or clamp a stale offset into unrelated content. */
data class ReplyProgress(
    val activeReasoningStartUtf16: Int?,
    val textBeforeToolsUtf16: Int,
    val lastTextStartUtf16: Int = 0,
) {
    fun activeReasoning(reasoning: String): String? {
        val start = activeReasoningStartUtf16 ?: return null
        return if (reasoning.hasBoundary(start)) reasoning.substring(start).takeIf { it.isNotBlank() } else null
    }

    /** The last words are the answer, also while a tool runs after them. */
    fun answerOffset(content: String): Int? {
        if (textBeforeToolsUtf16 <= 0 || !content.hasBoundary(textBeforeToolsUtf16)) return null
        return lastTextStart(content).takeIf { start ->
            content.hasBoundary(start) && (0 until start).any { !content[it].isWhitespace() }
        }
    }

    /** A tool has run and no words have followed it yet. */
    fun betweenSteps(content: String): Boolean =
        textBeforeToolsUtf16 > 0 && (textBeforeToolsUtf16 until content.length).all { content[it].isWhitespace() }

    /** The boundaries once a tool starts after these words. */
    fun atTool(content: String) = ReplyProgress(null, content.length, lastTextStart(content))

    private fun lastTextStart(content: String): Int =
        if ((textBeforeToolsUtf16 until content.length).any { !content[it].isWhitespace() }) textBeforeToolsUtf16
        else lastTextStartUtf16

    private fun String.hasBoundary(offset: Int): Boolean = offset in 0..length &&
        !(offset in 1 until length && this[offset - 1].isHighSurrogate() && this[offset].isLowSurrogate())

    companion object {
        fun decode(raw: JsonElement?): ReplyProgress? {
            val obj = raw as? JsonObject ?: return null
            fun offset(field: String): Int? = (obj[field] as? JsonPrimitive)?.takeUnless { it.isString }
                ?.intOrNull?.takeIf { it >= 0 }
            val active = if (obj["active_reasoning_start_utf16"] == null || obj["active_reasoning_start_utf16"] == JsonNull) null
                else offset("active_reasoning_start_utf16") ?: return null
            return ReplyProgress(active, offset("text_before_tools_utf16") ?: return null, offset("last_text_start_utf16") ?: 0)
        }
    }
}

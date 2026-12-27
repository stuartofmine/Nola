package com.nola.ui.screen.chat

import com.nola.domain.projection.ConversationProjectionV1

/** Published text remains visible when a later tool or UI surface arrives. */
internal fun executionAnswer(parts: List<ConversationProjectionV1.Part>, fallback: String): String {
    // Only legacy messages with no Parts at all use the flattened body. A
    // tool-only turn can have metadata there, or a review may withhold text.
    if (parts.isEmpty()) return fallback
    val text = parts.filterIsInstance<ConversationProjectionV1.Part.Text>()
    if (text.size == 1) return text.single().disclosedMarkdown
    if (text.isNotEmpty()) return text.joinToString("") { it.disclosedMarkdown }
    return parts.asSequence().filterIsInstance<ConversationProjectionV1.Part.Historical>()
        .filter { it.projection.canonicalKind == "text" }
        .joinToString("") { it.projection.timelineText.orEmpty() }
}

/** Message liveness wins over stale part state when restoring history. */
internal fun reasoningIsFinished(state: ConversationProjectionV1.ActivityState, isLive: Boolean): Boolean =
    !isLive || state in setOf(
        ConversationProjectionV1.ActivityState.Completed,
        ConversationProjectionV1.ActivityState.Sealed,
        ConversationProjectionV1.ActivityState.Cancelled,
        ConversationProjectionV1.ActivityState.Failed,
    )

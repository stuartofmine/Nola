package com.nola.ui.screen.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.projection.sourceCardFacts

/** Renderer-only grouping. Input order is the canonical order, never a sort key. */
internal sealed interface CanonicalMessageBlock {
    val key: String
    data class Activity(val parts: List<ConversationProjectionV1.Part>) : CanonicalMessageBlock {
        override val key: String get() = parts.first().partId
    }
    data class Part(val part: ConversationProjectionV1.Part) : CanonicalMessageBlock {
        override val key: String get() = part.partId
    }
}

internal fun canonicalMessageBlocks(parts: List<ConversationProjectionV1.Part>): List<CanonicalMessageBlock> = buildList {
    // Keep a single disclosure at the first activity. The relative order of the
    // prose, attachments, sources and UI surfaces, and of the activities, is unchanged.
    val activity = parts.filter { it is ConversationProjectionV1.Part.Reasoning || it is ConversationProjectionV1.Part.Tool }
    parts.forEach { part ->
        when {
            part === activity.firstOrNull() -> add(CanonicalMessageBlock.Activity(activity))
            part is ConversationProjectionV1.Part.Reasoning || part is ConversationProjectionV1.Part.Tool -> Unit
            part is ConversationProjectionV1.Part.Text && part.disclosedMarkdown.isEmpty() -> Unit
            else -> add(CanonicalMessageBlock.Part(part))
        }
    }
}

/** Only the user's choices are saved. Inputs, results and runtime state remain in Core. */
data class CanonicalActivityDisclosureChoices(
    val expanded: Boolean = false,
    val detailsCallIds: Set<String> = emptySet(),
) {
    // If a second call arrives, keep the first call that the user already opened visible.
    fun toggle(singleCallId: String? = null) = copy(
        expanded = !expanded,
        detailsCallIds = if (!expanded && singleCallId != null) detailsCallIds + singleCallId else detailsCallIds,
    )

    fun details(callId: String, value: Boolean) =
        copy(detailsCallIds = if (value) detailsCallIds + callId else detailsCallIds - callId)
}

private val activityChoicesSaver = listSaver<CanonicalActivityDisclosureChoices, String>(
    save = { listOf(it.expanded.toString()) + it.detailsCallIds },
    restore = { CanonicalActivityDisclosureChoices(it.first().toBoolean(), it.drop(1).toSet()) },
)

@Composable
internal fun rememberActivityChoices(conversationId: String, messageId: String) =
    rememberSaveable(conversationId, messageId, stateSaver = activityChoicesSaver) {
        mutableStateOf(CanonicalActivityDisclosureChoices())
    }

/** Only display aliases collapse. Canonical Part ownership and pinpoint ranges remain intact. */
internal fun canonicalBibliography(parts: List<ConversationProjectionV1.Part>) = parts.mapNotNull { part ->
    part.sourceCardFacts()?.let { part to it }
}.distinctBy { (_, facts) -> listOf(facts.uri.ifBlank { facts.sourceId }, facts.location, facts.range) }

package com.nola.ui.screen.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.projection.CONVERSATION_SURFACE_MESSAGE_STATE_META_KEY
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.projection.sourceCardFacts

internal const val MESSAGE_DISPLAY_TEXT_META_KEY = "nola.displayMessage"

internal data class MessagePresentation(
    val answer: String,
    val blocks: List<CanonicalMessageBlock> = emptyList(),
    val preamble: String? = null,
)

// Use the exact same grouping for the bubble, long press, quote and Markdown actions.
internal fun messagePresentation(message: ConversationMessage, streaming: Boolean): MessagePresentation {
    val isUser = message.role == ChatRole.user
    val state = message.meta?.get(CONVERSATION_SURFACE_MESSAGE_STATE_META_KEY)
    val canFold = !isUser && state != "cancelled" && state != "failed"
    val blocks = if (message.canonicalParts.isEmpty()) emptyList() else canonicalMessageBlocks(
        message.canonicalParts.filterNot {
            it is ConversationProjectionV1.Part.Source || it is ConversationProjectionV1.Part.Citation
        },
        foldProgress = canFold && (streaming || state == "completed"),
    )
    if (isUser) return MessagePresentation(message.meta?.get(MESSAGE_DISPLAY_TEXT_META_KEY) ?: message.text, blocks)
    if (message.canonicalParts.isNotEmpty()) {
        val prose = blocks.mapNotNull { (it as? CanonicalMessageBlock.Part)?.part }
        return MessagePresentation(executionAnswer(prose, ""), blocks)
    }
    val text = executionAnswer(message.historicalParts, message.text)
    val split = if (canFold && message.historicalParts.isEmpty()) message.replyProgress?.answerOffset(text) else null
    return if (split == null) MessagePresentation(text)
    else MessagePresentation(text.substring(split), preamble = text.substring(0, split))
}

internal fun visibleMessageDisplayText(message: ConversationMessage): String =
    messagePresentation(message, streaming = false).answer

/** Renderer-only grouping. Input order is the canonical order, never a sort key. */
internal sealed interface CanonicalMessageBlock {
    val key: String
    data class Activity(
        val parts: List<ConversationProjectionV1.Part>,
        val hasAnswer: Boolean,
    ) : CanonicalMessageBlock {
        override val key: String get() = parts.first { it !is ConversationProjectionV1.Part.Text }.partId
    }
    data class Part(val part: ConversationProjectionV1.Part) : CanonicalMessageBlock {
        override val key: String get() = part.partId
    }
}

internal fun canonicalMessageBlocks(
    parts: List<ConversationProjectionV1.Part>,
    foldProgress: Boolean = false,
): List<CanonicalMessageBlock> = buildList {
    // Keep a single disclosure at the first activity. The relative order of the
    // prose, attachments, sources and UI surfaces, and of the activities, is unchanged.
    // The last words are the answer, also while a tool runs after them.
    val answer = if (foldProgress) parts.indexOfLast {
        it is ConversationProjectionV1.Part.Text && it.disclosedMarkdown.isNotBlank()
    } else -1
    val lastTool = parts.subList(0, answer.coerceAtLeast(0)).indexOfLast {
        it is ConversationProjectionV1.Part.Tool && !it.isCompactionStatus()
    }
    fun isActivity(index: Int, part: ConversationProjectionV1.Part): Boolean =
        part is ConversationProjectionV1.Part.Reasoning || part is ConversationProjectionV1.Part.Tool ||
            (index < lastTool && part is ConversationProjectionV1.Part.Text && part.disclosedMarkdown.isNotBlank())
    val activity = parts.filterIndexed(::isActivity)
    // A text part is sealed before a new reasoning step, so isFinal alone
    // cannot distinguish an earlier preamble from the current answer.
    val hasAnswer = parts.lastOrNull {
        it is ConversationProjectionV1.Part.Reasoning || it is ConversationProjectionV1.Part.Tool ||
            (it is ConversationProjectionV1.Part.Text && it.disclosedMarkdown.isNotBlank())
    } is ConversationProjectionV1.Part.Text
    parts.forEachIndexed { index, part ->
        when {
            part === activity.firstOrNull() -> add(CanonicalMessageBlock.Activity(activity, hasAnswer))
            isActivity(index, part) -> Unit
            part is ConversationProjectionV1.Part.Text && part.disclosedMarkdown.isEmpty() -> Unit
            else -> add(CanonicalMessageBlock.Part(part))
        }
    }
}

/** Only the user's choices are saved. Inputs, results and runtime state remain in Core. */
data class CanonicalActivityDisclosureChoices(
    val choice: Boolean? = null,
    val detailsCallIds: Set<String> = emptySet(),
) {
    // If a second call arrives, keep the first call that the user already opened visible.
    fun toggle(expanded: Boolean, singleCallId: String? = null) = copy(
        choice = !expanded,
        detailsCallIds = if (!expanded && singleCallId != null) detailsCallIds + singleCallId else detailsCallIds,
    )

    fun details(callId: String, value: Boolean) =
        copy(detailsCallIds = if (value) detailsCallIds + callId else detailsCallIds - callId)
}

private val activityChoicesSaver = listSaver<CanonicalActivityDisclosureChoices, String>(
    save = { listOf(it.choice?.toString().orEmpty()) + it.detailsCallIds },
    restore = { CanonicalActivityDisclosureChoices(it.firstOrNull()?.toBooleanStrictOrNull(), it.drop(1).toSet()) },
)

@Composable
internal fun rememberActivityChoices(conversationId: String, messageId: String) =
    androidx.compose.runtime.key(conversationId, messageId) { // Rows are reused, see rememberSaveableFor.
        rememberSaveable(stateSaver = activityChoicesSaver) { mutableStateOf(CanonicalActivityDisclosureChoices()) }
    }

/** Only display aliases collapse. Canonical Part ownership and pinpoint ranges remain intact. */
internal fun canonicalBibliography(parts: List<ConversationProjectionV1.Part>) = parts.mapNotNull { part ->
    part.sourceCardFacts()?.let { part to it }
}.distinctBy { (_, facts) -> listOf(facts.uri.ifBlank { facts.sourceId }, facts.location, facts.range) }

package com.nola.domain.projection

import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.model.encodeAgentTraceProjectionForMeta
import com.nola.domain.model.encodeHostToolEventsForMeta

internal const val CONVERSATION_SURFACE_LIVE_META_KEY = "nola.surface.live"
internal const val CONVERSATION_SURFACE_PLACEHOLDER_META_KEY = "nola.surface.placeholder"
internal const val CONVERSATION_SURFACE_CURRENT_TOOL_CALL_META_KEY = "nola.surface.currentToolCallID"
internal const val CONVERSATION_SURFACE_MESSAGE_STATE_META_KEY = "nola.surface.messageState"

/**
 * Projects the canonical Application read model into Android's chat history model.
 *
 * This type is intentionally pure. It never repairs Host events, writes Store
 * rows, or combines transport deltas. The Application projection is the only
 * durable source; Compose may layer an active response over these messages
 * while a Run is in progress.
 */
object CanonicalConversationProjector {
    /** Merge one committed message without dropping paged history or replacing
     * unrelated rows with an older bounded admission window. */
    fun mergeJournalMessage(
        existing: List<ConversationMessage>,
        admissionWindow: List<ConversationMessage>,
        updated: ConversationMessage,
    ): List<ConversationMessage> {
        require(existing.all { it.conversationId == updated.conversationId } &&
            admissionWindow.all { it.conversationId == updated.conversationId })
        require(admissionWindow.any { it.id == updated.id }) { "Journal message has no canonical admission" }
        // Replace the optimistic user row too. Its local copy lacks the
        // canonical revision needed to edit or resend after completion.
        val admissions = admissionWindow.associateBy { it.id }
        val messages = existing.mapTo(ArrayList(existing.size)) { row ->
            when {
                row.id == updated.id -> updated
                row.role == ChatRole.user && row.meta?.get("nola.canonicalMessageRevision") == null ->
                    admissions[row.id] ?: row
                else -> row
            }
        }
        val known = messages.mapTo(HashSet()) { it.id }
        for ((position, admitted) in admissionWindow.withIndex()) {
            if (!known.add(admitted.id)) continue
            val preceding = admissionWindow.take(position).asReversed()
                .firstNotNullOfOrNull { prior -> messages.indexOfFirst { it.id == prior.id }.takeIf { it >= 0 } }
            val following = admissionWindow.drop(position + 1)
                .firstNotNullOfOrNull { next -> messages.indexOfFirst { it.id == next.id }.takeIf { it >= 0 } }
            messages.add(preceding?.plus(1) ?: following ?: messages.size, if (admitted.id == updated.id) updated else admitted)
        }
        return messages
    }

    fun project(projection: ConversationProjectionV1): List<ConversationMessage> =
        orderedMessages(projection)
            // System messages remain in the canonical projection for audit and
            // replay, but they are protocol context rather than chat timeline
            // rows. iOS applies the same presentation boundary.
            .filter { it.role != ConversationProjectionV1.Role.System }
            .map { message ->
            val text = message.parts
                .filterIsInstance<ConversationProjectionV1.Part.Text>()
                .joinToString(separator = "") { it.disclosedMarkdown }
            val reasoning = message.parts
                .mapNotNull { (it as? ConversationProjectionV1.Part.Reasoning)?.summary }
                .joinToString(separator = "\n")
            val tools = message.parts
                .filterIsInstance<ConversationProjectionV1.Part.Tool>()
                .map(::toolEvent)
            val currentToolCallId = message.parts
                .filterIsInstance<ConversationProjectionV1.Part.Tool>()
                .firstOrNull { it.partId == projection.surface.currentActivityPartId }
                ?.toolCallId
            val metadata = buildMap {
                encodeHostToolEventsForMeta(tools)?.let(::putAll)
                putAll(
                    encodeAgentTraceProjectionForMeta(
                        thinking = reasoning,
                        phase = message.state.name.lowercase(),
                    ),
                )
                if (message.role == ConversationProjectionV1.Role.User) {
                    message.attachmentPayload?.let { put("nola.attachments", it) }
                }
                put("nola.canonicalMessageID", message.messageId)
                put("nola.canonicalMessageRevision", message.revision.toString())
                if (message.role == ConversationProjectionV1.Role.Assistant) {
                    put("nola.context.usedTokens", projection.contextUsage.usedTokens.toString())
                    put("nola.context.limitTokens", projection.contextUsage.windowTokens.toString())
                    put(
                        CONVERSATION_SURFACE_LIVE_META_KEY,
                        (projection.surface.liveMessageId == message.messageId).toString(),
                    )
                    put(
                        CONVERSATION_SURFACE_PLACEHOLDER_META_KEY,
                        (
                            projection.surface.liveMessageId == message.messageId &&
                                projection.surface.showAssistantPlaceholder
                            ).toString(),
                    )
                    put(CONVERSATION_SURFACE_MESSAGE_STATE_META_KEY, message.state.name.lowercase())
                    currentToolCallId?.let {
                        put(CONVERSATION_SURFACE_CURRENT_TOOL_CALL_META_KEY, it)
                    }
                }
            }
            ConversationMessage(
                id = message.messageId,
                conversationId = projection.conversationId,
                role = when (message.role) {
                    ConversationProjectionV1.Role.User -> ChatRole.user
                    ConversationProjectionV1.Role.Assistant -> ChatRole.assistant
                    ConversationProjectionV1.Role.System -> ChatRole.system
                },
                text = text,
                createdAt = message.createdAtMs,
                meta = metadata.takeIf(Map<String, String>::isNotEmpty),
                replyAttribution = message.replyAttribution,
                expertMentions = message.expertMentions,
                canonicalParts = message.parts,
            )
            }

    private fun orderedMessages(
        projection: ConversationProjectionV1,
    ): List<ConversationProjectionV1.Message> {
        val byId = projection.messages.associateBy { it.messageId }
        val orderedIds = buildList {
            addAll(projection.surface.committedMessageIds)
            projection.surface.liveMessageId?.let(::add)
            addAll(projection.messages.map { it.messageId })
        }.distinct()
        return orderedIds.mapNotNull(byId::get)
    }

    private fun toolEvent(part: ConversationProjectionV1.Part.Tool) = HostAgentToolEvent(
        id = part.toolCallId,
        toolName = part.capabilityId,
        argsPreview = part.input.toString(),
        status = when (part.state) {
            ConversationProjectionV1.ActivityState.Pending -> "pending"
            ConversationProjectionV1.ActivityState.Running -> "running"
            ConversationProjectionV1.ActivityState.WaitingForPermission -> "permission_required"
            ConversationProjectionV1.ActivityState.WaitingForInput -> "waiting_for_input"
            ConversationProjectionV1.ActivityState.Completed -> "completed"
            ConversationProjectionV1.ActivityState.Sealed -> "sealed"
            ConversationProjectionV1.ActivityState.Cancelled -> "cancelled"
            ConversationProjectionV1.ActivityState.Failed -> "failed"
        },
        resultSummary = part.summary,
        detailPreview = part.outputPreview,
        error = part.state == ConversationProjectionV1.ActivityState.Failed,
    )

    /** An older page in front of what is shown. A message that both hold stays once. */
    fun withOlderPage(older: List<ConversationMessage>, current: List<ConversationMessage>): List<ConversationMessage> =
        (older + current).distinctBy { it.meta?.get("nola.canonicalMessageID") ?: it.id }
}

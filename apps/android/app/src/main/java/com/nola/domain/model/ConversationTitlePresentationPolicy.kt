package com.nola.domain.model

object ConversationTitlePresentationPolicy {
    // The Core uses an empty title until the first message. A user may
    // explicitly name a conversation "New conversation" in any language.
    fun displayTitle(title: String?, conversationId: String?, fallback: String): String {
        val text = title.orEmpty().trim()
        val id = conversationId.orEmpty().trim()
        return if (text.isEmpty() || text == id || (id.isNotEmpty() && text == "Conversation ${id.take(8)}")) {
            fallback
        } else text
    }
}

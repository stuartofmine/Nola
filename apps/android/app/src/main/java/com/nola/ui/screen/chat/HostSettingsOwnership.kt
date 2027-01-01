package com.nola.ui.screen.chat

import com.nola.domain.model.ModelInfo
import com.nola.llm.provider.WebAgentProvider

internal fun ChatUiState.selectsHost(configuration: WebAgentProvider.Config): Boolean {
    val binding = executionHostBinding ?: return false
    return currentModel?.source == ModelInfo.ModelSource.WebHost &&
        binding.baseURL == configuration.hostBaseUrl &&
        binding.tlsCertificateSHA256.orEmpty() == configuration.pinnedCertificateSha256
}

/** A capability refresh belongs to a selection AND its frozen connection.
 * No credentials are logged or persisted by this in-memory admission gate. */
internal class HostSettingsOwnership {
    class Request internal constructor(
        internal val sequence: Long,
        val conversationId: String?,
        val owner: ConversationComposerDrafts.ReadOwner,
        val configuration: WebAgentProvider.Config,
    )

    private var sequence = 0L

    fun invalidate() { sequence++ }

    fun begin(
        conversationId: String?,
        owner: ConversationComposerDrafts.ReadOwner,
        configuration: WebAgentProvider.Config,
    ): Request = Request(++sequence, conversationId, owner, configuration.copy())

    fun accepts(
        request: Request,
        state: ChatUiState,
        owner: ConversationComposerDrafts.ReadOwner,
        firstConversationId: String?,
        configuration: WebAgentProvider.Config?,
    ): Boolean {
        if (request.sequence != sequence || request.owner != owner ||
            request.configuration != configuration || !state.selectsHost(request.configuration)) return false
        // A draft can become its own first conversation. A bound conversation never changes owners.
        return request.conversationId == state.conversationId ||
            (request.conversationId == null && firstConversationId != null && firstConversationId == state.conversationId)
    }
}

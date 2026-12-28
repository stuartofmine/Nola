package com.nola.ui.screen.chat

/** Presentation only. Never derives permission from text, tool name or execution location. */
internal data class PendingPermissionNavigationTarget(
    val count: Int,
    val toolName: String,
    val itemIndex: Int,
    val itemKey: String,
)

/** Mirrors LazyColumn order. A queue renders only its head, regardless of badge count. */
internal class TranscriptLayout(state: ChatUiState, messages: Int, earlier: Boolean, failure: Boolean) {
    val empty = messages == 0 && !state.processingState.isGenerating
    val rejected = state.rejectedQueuedUiAction?.takeIf { it.identity.conversationId == state.conversationId }
    val summary = state.v2CompactionSummary?.takeIf { it.isNotBlank() }
    val question = state.userQuestionQueue.firstOrNull()
    val host = state.hostPermissionQueue.firstOrNull()
    val local = state.agentPermissionRequest?.takeIf { state.agentPermissionAction == null }
    val recovery = state.unknownEffectRecovery?.takeIf { it.conversationId == state.conversationId }

    val headerCount = empty.row + earlier.row + failure.row + (rejected != null).row +
        (state.compactionSourceStatus != CompactionSourceStatus.Idle).row
    private val permissionIndex = headerCount + messages + (summary != null).row + (question != null).row
    val tailIndex = permissionIndex + (host != null).row + (local != null).row +
        (recovery != null).row + (state.error != null).row
    val endsWithQuestion = question != null && tailIndex == permissionIndex
    val permission = when {
        host != null -> PendingPermissionNavigationTarget(
            state.hostPermissionQueue.size + (local != null).row, host.toolName, permissionIndex, "host_permission_${host.id}"
        )
        local != null -> PendingPermissionNavigationTarget(
            1, local.toolName, permissionIndex, "local_agent_permission_${local.requestId}"
        )
        else -> null
    }
}

private val Boolean.row: Int get() = if (this) 1 else 0

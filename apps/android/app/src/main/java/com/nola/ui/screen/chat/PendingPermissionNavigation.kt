package com.nola.ui.screen.chat

/** Presentation only. Never derives permission from text, tool name or execution location. */
internal data class PendingPermissionNavigationTarget(
    val count: Int,
    val toolName: String,
    val itemIndex: Int,
    val itemKey: String,
)

internal fun ChatUiState.pendingPermissionNavigation(
    messageCount: Int,
    hasUiSurfaceFailure: Boolean = false,
    dockedV2SurfaceCount: Int = v2UiSurfaces.size,
): PendingPermissionNavigationTarget? {
    val hostQueue = hostPermissionQueue
    val host = hostQueue.firstOrNull()
    // Once the system picker/permission UI has taken over, its local card is
    // deliberately absent; do not offer a shortcut to a nonexistent item.
    val local = agentPermissionRequest.takeIf { agentPermissionAction == null }
    val count = hostQueue.size + (if (local != null) 1 else 0)
    if (count == 0) return null
    val emptyStateCount = if (messageCount == 0 && !processingState.isGenerating) 1 else 0
    val sourceStatusCount = if (compactionSourceStatus != CompactionSourceStatus.Idle) 1 else 0
    val rejectedUiActionCount = if (rejectedQueuedUiAction?.takeIf { it.identity.conversationId == conversationId } != null) 1 else 0
    val uiSurfaceFailureCount = if (hasUiSurfaceFailure) 1 else 0
    val v2CompactionSummaryCount = if (!v2CompactionSummary.isNullOrBlank()) 1 else 0
    val v2UiSurfacesCount = dockedV2SurfaceCount.coerceAtLeast(0)
    val v2UserQuestionCount = if (userQuestionQueue.isNotEmpty()) 1 else 0
    return PendingPermissionNavigationTarget(
        count = count,
        toolName = host?.toolName ?: requireNotNull(local).toolName,
        // Permission cards follow empty/header rows, messages, and V2 summary/surface/question items.
        // chat-transcript-tail sits at the very end of the LazyColumn after all cards.
        itemIndex = emptyStateCount +
            sourceStatusCount +
            rejectedUiActionCount +
            uiSurfaceFailureCount +
            messageCount +
            v2CompactionSummaryCount +
            v2UiSurfacesCount +
            v2UserQuestionCount,
        itemKey = host?.let { "host_permission_${it.id}" }
            ?: "local_agent_permission_${requireNotNull(local).requestId}",
    )
}

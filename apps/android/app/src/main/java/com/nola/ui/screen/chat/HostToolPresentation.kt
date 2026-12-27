// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Pure Host tool result reduction and bounded capability activity presentation.

package com.nola.ui.screen.chat

import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.projection.ConversationProjectionV1.ActivityState

internal fun upsertHostToolEvent(
    events: List<HostAgentToolEvent>,
    event: HostAgentToolEvent
): List<HostAgentToolEvent> {
    val index = events.indexOfFirst { it.id == event.id }
    if (index < 0) return events + event
    if (!events[index].hasUnfinishedStatus() && event.hasUnfinishedStatus()) return events
    return events.toMutableList().also { it[index] = event }
}

internal fun HostAgentToolEvent.hasUnfinishedStatus() = when (status.lowercase()) {
    "running", "pending", "permission_required", "permissionrequired", "waiting_for_permission", "waiting_for_input" -> true
    else -> false
}

// Permission prompts carry interaction IDs. Show the active prompt on the
// header and reserve the call list for actual Core tool IDs.
internal val ChatUiState.toolInteraction: ActivityState?
    get() = when {
        agentPermissionRequest?.capability == "user_question" ->
            ActivityState.WaitingForInput
        agentPermissionRequest != null || permissionRequest != null ->
            ActivityState.WaitingForPermission
        userQuestionQueue.isNotEmpty() ->
            ActivityState.WaitingForInput
        else -> null
    }

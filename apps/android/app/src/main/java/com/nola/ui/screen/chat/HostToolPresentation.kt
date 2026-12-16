// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Pure Host tool result reduction and bounded capability activity presentation.

package com.nola.ui.screen.chat

import com.nola.ui.components.HostToolVisualKind
import com.nola.ui.components.resolveHostToolVisualKind
import com.nola.domain.model.HostAgentPermissionRequest
import com.nola.domain.model.HostAgentToolEvent

internal fun upsertHostToolEvent(
    events: List<HostAgentToolEvent>,
    event: HostAgentToolEvent
): List<HostAgentToolEvent> {
    val index = events.indexOfFirst { it.id == event.id }
    if (index < 0) return events + event
    return events.toMutableList().also { it[index] = event }
}

internal data class HostToolActivityPresentation(
    val state: HostToolVisualKind,
    val count: Int,
)

internal fun hostToolActivityPresentation(
    events: List<HostAgentToolEvent>
): HostToolActivityPresentation {
    val counts = events.groupingBy { resolveHostToolVisualKind(it.status, it.error) }.eachCount()
    for (active in listOf(HostToolVisualKind.PermissionRequired, HostToolVisualKind.Running)) {
        counts[active]?.let { return HostToolActivityPresentation(active, it) }
    }
    return HostToolActivityPresentation(counts.keys.singleOrNull() ?: HostToolVisualKind.Neutral, events.size)
}

internal fun transitionHostToolPermission(
    events: List<HostAgentToolEvent>,
    request: HostAgentPermissionRequest,
    status: String,
    failed: Boolean = false,
): List<HostAgentToolEvent> {
    val existing = events.firstOrNull { it.id == request.id }
    val event = existing?.copy(status = status, error = failed) ?: HostAgentToolEvent(
        id = request.id,
        toolName = request.toolName,
        args = request.args,
        argsPreview = request.args.entries.joinToString(separator = "\n") { (key, value) ->
            "$key: $value"
        },
        status = status,
        error = failed,
    )
    return upsertHostToolEvent(events, event)
}

package com.nola.ui.screen.chat

import com.nola.data.remote.sse.SseEvent
import com.nola.domain.model.HostAgentPermissionRequest

/**
 * Owns transient permission state for host and device-tool requests.
 *
 * Input: validated permission requests and user intent.
 * Output: the request currently eligible for resolution and duplicate-submission guards.
 */
internal class ChatPermissionSession {
    private val hostRequests = ArrayDeque<HostAgentPermissionRequest>()
    private val deviceToolRequests = LinkedHashMap<String, SseEvent.DeviceToolRequest>()
    private val instructionSubmissions = mutableSetOf<String>()
    private var rememberLocalGrant = false

    fun hostRequests(): List<HostAgentPermissionRequest> = hostRequests.toList()

    fun findHostRequest(requestId: String): HostAgentPermissionRequest? =
        hostRequests.firstOrNull { it.id == requestId }

    fun setHostRequests(requests: List<HostAgentPermissionRequest>) {
        hostRequests.clear()
        requests.forEach { enqueueHostRequest(it) }
    }

    fun enqueueHostRequest(request: HostAgentPermissionRequest) {
        val index = hostRequests.indexOfFirst { it.id == request.id }
        if (index >= 0) {
            hostRequests[index] = request
        } else {
            hostRequests.addLast(request)
        }
    }

    fun prependHostRequest(request: HostAgentPermissionRequest) {
        if (hostRequests.none { it.id == request.id }) {
            hostRequests.addFirst(request)
        }
    }

    fun removeHostRequest(requestId: String): HostAgentPermissionRequest? {
        val index = hostRequests.indexOfFirst { it.id == requestId }
        return if (index >= 0) hostRequests.removeAt(index) else null
    }

    fun deviceToolRequest(requestId: String): SseEvent.DeviceToolRequest? =
        deviceToolRequests[requestId]

    fun hasDeviceToolRequest(requestId: String): Boolean =
        deviceToolRequests.containsKey(requestId)

    fun putDeviceToolRequest(request: SseEvent.DeviceToolRequest) {
        deviceToolRequests[request.id] = request
    }

    fun takeDeviceToolRequest(requestId: String): SseEvent.DeviceToolRequest? =
        deviceToolRequests.remove(requestId)

    fun beginInstruction(requestId: String): Boolean = instructionSubmissions.add(requestId)

    fun finishInstruction(requestId: String) {
        instructionSubmissions.remove(requestId)
    }

    fun isSubmittingInstruction(requestId: String): Boolean = requestId in instructionSubmissions

    fun rememberLocalGrant(remember: Boolean) {
        rememberLocalGrant = remember
    }

    fun shouldRememberLocalGrant(): Boolean = rememberLocalGrant

    fun clearLocalGrantPreference() {
        rememberLocalGrant = false
    }

    /** Preserve unanswered cards across an SSE disconnect. A live observation, when
     * supported by the Host, is authoritative about which challenges still exist. */
    fun retainSourceRequests(pending: Set<String>? = null) {
        deviceToolRequests.entries.removeAll { (id, request) ->
            request.capability != com.nola.core.AndroidConversationDataTools.CAPABILITY ||
                request.expired() || (pending != null && id !in pending)
        }
        hostRequests.removeAll { it.deviceBridge && it.id !in deviceToolRequests }
    }

    /** Handing back a chat ends its phone data offer, even if its Host run continues. */
    fun dropSourceRequests() {
        val revoked = deviceToolRequests.filterValues {
            it.capability == com.nola.core.AndroidConversationDataTools.CAPABILITY
        }.keys
        deviceToolRequests.keys.removeAll(revoked)
        hostRequests.removeAll { it.deviceBridge && it.id in revoked }
    }

    fun clear() {
        hostRequests.clear()
        deviceToolRequests.clear()
        instructionSubmissions.clear()
        rememberLocalGrant = false
    }
}

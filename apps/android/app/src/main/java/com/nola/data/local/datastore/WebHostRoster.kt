// SPDX-License-Identifier: Apache-2.0
package com.nola.data.local.datastore

import com.nola.core.NolaJson
import com.nola.data.remote.api.isLocalOrPrivateWebHost
import com.nola.data.remote.api.normalizeWebHostBaseUrl
import com.nola.data.remote.dto.VerifiedHostTransport
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import java.net.URI

@Serializable
data class SavedWebHostProfile(
    val id: String,
    val identity: String = "",
    @SerialName("display_name") val displayName: String,
    val address: String,
    val pin: String = "",
    @SerialName("last_connected_at_ms") val lastConnectedAtMs: Long = 0L,
    @SerialName("last_workspace_root") val lastWorkspaceRoot: String? = null,
    @SerialName("last_model_names") val lastModelNames: List<String> = emptyList(),
    @SerialName("last_latency_ms") val lastLatencyMs: Int? = null,
    @SerialName("last_transport_tag") val lastTransportTag: String? = null,
)

fun inferWebHostTransportTag(
    address: String,
    verifiedTransport: VerifiedHostTransport? = null,
): String {
    val host = runCatching { URI(normalizeWebHostBaseUrl(address)).host?.lowercase().orEmpty() }.getOrDefault("")
    return when {
        host.startsWith("relay-") && host.endsWith(".localhost") -> "Relay E2EE"
        verifiedTransport == VerifiedHostTransport.Tailcat -> "Tailcat"
        isLocalOrPrivateWebHost(address) -> "LAN"
        else -> "Direct"
    }
}

data class WebHostRosterState(
    val hosts: List<SavedWebHostProfile> = emptyList(),
    val activeHostId: String? = null,
) {
    val activeHost: SavedWebHostProfile?
        get() = activeHostId?.let { id -> hosts.firstOrNull { it.id == id } }
}

private val rosterJson = NolaJson.Wire

internal fun defaultWebHostDisplayName(address: String): String {
    val parsed = runCatching { URI(address) }.getOrNull()
    val host = parsed?.host?.takeIf { it.isNotBlank() }
    val port = parsed?.port?.takeIf { it > 0 }
    return when {
        host != null && host.startsWith("relay-") && host.endsWith(".localhost") ->
            "Nola · ${host.removePrefix("relay-").take(8).uppercase()}"
        host != null && port != null -> "$host:$port"
        host != null -> host
        address.isNotBlank() -> address.removePrefix("https://").removePrefix("http://").trimEnd('/')
        else -> "Nola Host"
    }
}

internal fun canonicalWebHostProfileId(identity: String, normalizedAddress: String): String =
    identity.trim().ifBlank { normalizedAddress.lowercase() }

fun decodeWebHostRoster(rawJson: String?): List<SavedWebHostProfile> {
    if (rawJson.isNullOrBlank()) return emptyList()
    return runCatching {
        rosterJson.decodeFromString<List<SavedWebHostProfile>>(rawJson)
    }.getOrDefault(emptyList())
}

fun encodeWebHostRoster(hosts: List<SavedWebHostProfile>): String =
    rosterJson.encodeToString(hosts)

fun migrateLegacyWebHostProfile(
    address: String,
    identity: String,
    pin: String,
    nowMs: Long = System.currentTimeMillis(),
): SavedWebHostProfile? {
    val trimmedAddress = address.trim()
    if (trimmedAddress.isEmpty()) return null
    val normalizedAddress = runCatching { normalizeWebHostBaseUrl(trimmedAddress) }.getOrDefault(trimmedAddress)
    val cleanIdentity = identity.trim()
    val id = canonicalWebHostProfileId(cleanIdentity, normalizedAddress)
    return SavedWebHostProfile(
        id = id,
        identity = cleanIdentity,
        displayName = defaultWebHostDisplayName(normalizedAddress),
        address = normalizedAddress,
        pin = pin.trim(),
        lastConnectedAtMs = nowMs,
    )
}

fun upsertWebHostInRoster(
    state: WebHostRosterState,
    profile: SavedWebHostProfile,
    makeActive: Boolean = true,
): Pair<WebHostRosterState, SavedWebHostProfile> {
    val normalizedAddress = runCatching { normalizeWebHostBaseUrl(profile.address) }.getOrDefault(profile.address.trim())
    val cleanIdentity = profile.identity.trim()
    val resolvedId = profile.id.trim().ifBlank { canonicalWebHostProfileId(cleanIdentity, normalizedAddress) }
    val existing = state.hosts.firstOrNull {
        it.id == resolvedId ||
            (cleanIdentity.isNotEmpty() && it.identity == cleanIdentity) ||
            it.address.equals(normalizedAddress, ignoreCase = true)
    }
    val finalId = existing?.id ?: resolvedId
    val resolvedDisplayName = profile.displayName.trim().ifBlank {
        existing?.displayName?.takeIf { it.isNotBlank() } ?: defaultWebHostDisplayName(normalizedAddress)
    }
    val merged = SavedWebHostProfile(
        id = finalId,
        identity = cleanIdentity.ifBlank { existing?.identity.orEmpty() },
        displayName = resolvedDisplayName,
        address = normalizedAddress,
        pin = profile.pin.trim(),
        lastConnectedAtMs = if (profile.lastConnectedAtMs > 0L) profile.lastConnectedAtMs else existing?.lastConnectedAtMs ?: 0L,
        lastWorkspaceRoot = profile.lastWorkspaceRoot ?: existing?.lastWorkspaceRoot,
        lastModelNames = if (profile.lastModelNames.isNotEmpty()) profile.lastModelNames else existing?.lastModelNames.orEmpty(),
        lastLatencyMs = profile.lastLatencyMs ?: existing?.lastLatencyMs,
        lastTransportTag = profile.lastTransportTag ?: existing?.lastTransportTag,
    )
    val remaining = state.hosts.filterNot {
        it.id == finalId ||
            (cleanIdentity.isNotEmpty() && it.identity == cleanIdentity) ||
            it.address.equals(normalizedAddress, ignoreCase = true)
    }
    val updatedHosts = (listOf(merged) + remaining).sortedByDescending { it.lastConnectedAtMs }
    val nextActiveId = if (makeActive) merged.id else state.activeHostId
    return WebHostRosterState(hosts = updatedHosts, activeHostId = nextActiveId) to merged
}

fun selectWebHostInRoster(
    state: WebHostRosterState,
    id: String,
    nowMs: Long = System.currentTimeMillis(),
): WebHostRosterState {
    val target = state.hosts.firstOrNull { it.id == id } ?: return state
    val updated = state.hosts.map {
        if (it.id == target.id) it.copy(lastConnectedAtMs = maxOf(it.lastConnectedAtMs, nowMs)) else it
    }.sortedByDescending { it.lastConnectedAtMs }
    return WebHostRosterState(hosts = updated, activeHostId = target.id)
}

fun removeWebHostFromRoster(
    state: WebHostRosterState,
    id: String,
): WebHostRosterState {
    val updated = state.hosts.filterNot { it.id == id }
    val nextActive = if (state.activeHostId == id) null else state.activeHostId
    return WebHostRosterState(hosts = updated, activeHostId = nextActive)
}

fun renameWebHostInRoster(
    state: WebHostRosterState,
    id: String,
    newName: String,
): Pair<WebHostRosterState, SavedWebHostProfile?> {
    val trimmed = newName.trim()
    if (trimmed.isEmpty()) return state to null
    var renamed: SavedWebHostProfile? = null
    val updated = state.hosts.map {
        if (it.id == id) {
            val next = it.copy(displayName = trimmed)
            renamed = next
            next
        } else {
            it
        }
    }
    return state.copy(hosts = updated) to renamed
}

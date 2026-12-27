// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.remote

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import com.nola.core.CoreRemoteHostClient
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asExecutor
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class DiscoveredLanHost(
    val id: String, val serviceName: String, val displayName: String, val hostId: String?,
    val origin: String, val port: Int, val tailcatAvailable: Boolean, val protocolVersion: String?,
)

object LanHostDiscoveryParser {
    private val HOSTNAME_LABEL_REGEX = Regex("^[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$")
    private val DISALLOWED_HOSTS = setOf("0.0.0.0", "::", "0:0:0:0:0:0:0:0", "localhost", "localhost.localdomain", "::1", "0:0:0:0:0:0:0:1")

    fun parse(serviceName: String, hostAddress: String?, port: Int, attributes: Map<String, ByteArray?>): DiscoveredLanHost? {
        val trimmed = serviceName.trim()
        if (trimmed.isEmpty() || port !in 1..65535) return null
        val host = normalizeHost(hostAddress)?.takeIf(::isAllowedLanHost) ?: return null
        val hostId = decodeTxt(attributes["host_id"])
        return DiscoveredLanHost(
            hostId ?: trimmed, trimmed, decodeTxt(attributes["name"]) ?: trimmed, hostId,
            if (':' in host) "http://[$host]:$port" else "http://$host:$port", port,
            decodeTxt(attributes["tailcat"]) == "1", decodeTxt(attributes["v"]),
        )
    }

    private fun decodeTxt(raw: ByteArray?): String? = raw?.takeIf { it.isNotEmpty() }?.toString(Charsets.UTF_8)?.trim()?.ifEmpty { null }

    private fun normalizeHost(raw: String?): String? {
        var host = raw?.trim()?.removePrefix("/") ?: return null
        if (host.startsWith("[") && host.endsWith("]") && host.length > 2) host = host.substring(1, host.length - 1)
        host = host.substringBefore('%').trimEnd('.')
        return host.takeIf { it.isNotEmpty() && it.none { c -> c.isWhitespace() || c == '/' || c == '@' || c == '?' || c == '#' } }
    }

    internal fun isAllowedLanHost(host: String): Boolean {
        val lower = host.lowercase()
        if (lower in DISALLOWED_HOSTS || lower.endsWith(".localhost")) return false
        parseIpv4Octets(lower)?.let { v4 ->
            if (v4[0] == 0 || v4[0] == 127 || (v4[0] == 169 && v4[1] == 254)) return false
            return v4[0] == 10 || (v4[0] == 172 && v4[1] in 16..31) || (v4[0] == 192 && v4[1] == 168)
        }
        if (':' in lower) return lower.all { it in '0'..'9' || it in 'a'..'f' || it == ':' } &&
            (lower.substringBefore(':').toIntOrNull(16)?.let { it in 0xfc00..0xfdff || it in 0xfe80..0xfebf } == true)
        return lower.endsWith(".local") && lower.split('.').let { it.size >= 2 && it.all(HOSTNAME_LABEL_REGEX::matches) }
    }

    private fun parseIpv4Octets(host: String): IntArray? {
        val parts = host.split('.')
        if (parts.size != 4) return null
        return IntArray(4) { i -> parts[i].toIntOrNull()?.takeIf { it in 0..255 } ?: return null }
    }
}

internal class LanHostDiscoveryRegistry {
    private val lock = Any()
    private val hostsByServiceName = LinkedHashMap<String, DiscoveredLanHost>()
    private val _hosts = MutableStateFlow<List<DiscoveredLanHost>>(emptyList())
    val hosts: StateFlow<List<DiscoveredLanHost>> = _hosts.asStateFlow()

    fun upsert(host: DiscoveredLanHost) = synchronized(lock) { hostsByServiceName[host.serviceName] = host; publishLocked() }
    fun removeByServiceName(serviceName: String) = synchronized(lock) { if (hostsByServiceName.remove(serviceName) != null) publishLocked() }
    fun clear() = synchronized(lock) { hostsByServiceName.clear(); _hosts.value = emptyList() }
    private fun publishLocked() { _hosts.value = hostsByServiceName.values.sortedWith(compareBy<DiscoveredLanHost> { it.displayName.lowercase() }.thenBy { it.id }) }
}

class AndroidLanHostDiscovery(context: Context) {
    companion object { const val SERVICE_TYPE = "_nola._tcp." }

    private val appContext = context.applicationContext
    private val nsdManager = appContext.getSystemService(Context.NSD_SERVICE) as? NsdManager
    private val wifiManager = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
    private val registry = LanHostDiscoveryRegistry()
    val hosts: StateFlow<List<DiscoveredLanHost>> = registry.hosts
    enum class Status { Idle, Searching, Failed }
    private val _status = MutableStateFlow(Status.Idle)
    val status = _status.asStateFlow()

    private val lock = Any()
    // Keep NSD callbacks ordered without retaining a thread for every cached screen.
    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val callbackExecutor = Dispatchers.IO.limitedParallelism(1).asExecutor()
    private var discoveryListener: NsdManager.DiscoveryListener? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private var sessionGeneration = 0L
    private val activeServiceCallbacks = LinkedHashMap<String, Any>()
    private val pendingResolveQueue = ArrayDeque<NsdServiceInfo>()
    private var resolveInFlight = false

    private fun isActive(generation: Long): Boolean = synchronized(lock) { sessionGeneration == generation }
    private fun unregisterCallback(manager: NsdManager?, callback: Any?) {
        if (manager != null && callback != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            runCatching { manager.unregisterServiceInfoCallback(callback as NsdManager.ServiceInfoCallback) }
        }
    }

    fun start() {
        stop()
        val manager = nsdManager ?: run { _status.value = Status.Failed; return }
        val generation: Long; val listener: NsdManager.DiscoveryListener
        synchronized(lock) {
            generation = ++sessionGeneration
            multicastLock = runCatching { wifiManager?.createMulticastLock("nola-lan-host-discovery")?.apply { setReferenceCounted(false); acquire() } }.getOrNull()
            listener = createDiscoveryListener(generation).also { discoveryListener = it }
            _status.value = Status.Searching
        }
        try {
            manager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
        } catch (_: RuntimeException) {
            finish(generation, Status.Failed)
            return
        }
        if (CoreRemoteHostClient.isAvailable) {
            // The bounded Core probe must not queue NSD updates behind its timeout.
            Dispatchers.IO.asExecutor().execute {
                if (!isActive(generation)) return@execute
                val discovered = runCatching { CoreRemoteHostClient.discoverLanHosts(timeoutMs = 1200) }.getOrDefault(emptyList())
                synchronized(lock) {
                    if (sessionGeneration == generation) discovered.forEach(registry::upsert)
                }
            }
        }
    }

    fun stop() = finish(null, Status.Idle)

    private fun finish(generation: Long?, result: Status) {
        val listenerToStop: NsdManager.DiscoveryListener?
        val callbacksToUnregister: List<Any>
        synchronized(lock) {
            // A stopped search can deliver failures after a new search has started.
            if (generation != null && generation != sessionGeneration) return
            sessionGeneration += 1L
            listenerToStop = discoveryListener; discoveryListener = null
            callbacksToUnregister = activeServiceCallbacks.values.toList(); activeServiceCallbacks.clear()
            pendingResolveQueue.clear(); resolveInFlight = false
            runCatching { if (multicastLock?.isHeld == true) multicastLock?.release() }; multicastLock = null
            registry.clear()
            _status.value = result
        }
        val manager = nsdManager ?: return
        if (generation == null && listenerToStop != null) runCatching { manager.stopServiceDiscovery(listenerToStop) }
        callbacksToUnregister.forEach { unregisterCallback(manager, it) }
    }

    private fun createDiscoveryListener(generation: Long) = object : NsdManager.DiscoveryListener {
        override fun onDiscoveryStarted(serviceType: String) = Unit
        override fun onDiscoveryStopped(serviceType: String) = finish(generation, Status.Idle)
        override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) = finish(generation, Status.Failed)
        override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) = finish(generation, Status.Failed)
        override fun onServiceFound(serviceInfo: NsdServiceInfo) { if (isActive(generation) && serviceInfo.serviceType.contains("_nola._tcp")) resolveService(serviceInfo, generation) }
        override fun onServiceLost(serviceInfo: NsdServiceInfo) {
            val name = serviceInfo.serviceName ?: return
            val cb = synchronized(lock) {
                if (sessionGeneration != generation) return
                pendingResolveQueue.removeAll { it.serviceName == name }
                registry.removeByServiceName(name)
                activeServiceCallbacks.remove(name)
            }
            unregisterCallback(nsdManager, cb)
        }
    }

    private fun resolveService(serviceInfo: NsdServiceInfo, generation: Long) {
        val manager = nsdManager ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val name = serviceInfo.serviceName ?: return
            val callback = object : NsdManager.ServiceInfoCallback {
                private fun clearSelf() = synchronized(lock) { if (activeServiceCallbacks[name] === this) activeServiceCallbacks.remove(name) }
                override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) { clearSelf() }
                override fun onServiceInfoCallbackUnregistered() { clearSelf() }
                override fun onServiceUpdated(resolvedInfo: NsdServiceInfo) {
                    synchronized(lock) { if (activeServiceCallbacks[name] === this) handleResolvedService(resolvedInfo) }
                }
                override fun onServiceLost() {
                    synchronized(lock) { if (activeServiceCallbacks[name] === this) registry.removeByServiceName(name) }
                }
            }
            val previous = synchronized(lock) { if (sessionGeneration != generation) return; activeServiceCallbacks.put(name, callback) }
            unregisterCallback(manager, previous)
            runCatching { manager.registerServiceInfoCallback(serviceInfo, callbackExecutor, callback) }.onFailure {
                synchronized(lock) { if (activeServiceCallbacks[name] === callback) activeServiceCallbacks.remove(name) }
                return
            }
            if (synchronized(lock) { activeServiceCallbacks[name] !== callback }) unregisterCallback(manager, callback)
        } else {
            val next = synchronized(lock) {
                if (sessionGeneration != generation) return
                pendingResolveQueue.removeAll { it.serviceName == serviceInfo.serviceName }; pendingResolveQueue.addLast(serviceInfo)
                if (resolveInFlight) null else { resolveInFlight = true; pendingResolveQueue.removeFirst() }
            }
            if (next != null) resolveLegacy(next, generation)
        }
    }

    @Suppress("DEPRECATION")
    private fun resolveLegacy(serviceInfo: NsdServiceInfo, generation: Long) {
        val manager = nsdManager ?: return
        runCatching {
            manager.resolveService(serviceInfo, object : NsdManager.ResolveListener {
                override fun onResolveFailed(failedInfo: NsdServiceInfo, errorCode: Int) = pumpNextLegacyResolve(generation)
                override fun onServiceResolved(resolvedInfo: NsdServiceInfo) {
                    synchronized(lock) { if (sessionGeneration == generation) handleResolvedService(resolvedInfo) }
                    pumpNextLegacyResolve(generation)
                }
            })
        }.onFailure { pumpNextLegacyResolve(generation) }
    }

    private fun pumpNextLegacyResolve(generation: Long) {
        val next = synchronized(lock) {
            if (sessionGeneration != generation) return
            pendingResolveQueue.removeFirstOrNull().also { if (it == null) resolveInFlight = false }
        }
        if (next != null) resolveLegacy(next, generation)
    }

    private fun handleResolvedService(resolvedInfo: NsdServiceInfo) {
        val hostAddress = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            resolvedInfo.hostAddresses.mapNotNull { it.hostAddress }.firstOrNull(LanHostDiscoveryParser::isAllowedLanHost)
                ?: resolvedInfo.hostAddresses.firstOrNull()?.hostAddress
        } else {
            @Suppress("DEPRECATION") resolvedInfo.host?.hostAddress
        }
        LanHostDiscoveryParser.parse(resolvedInfo.serviceName.orEmpty(), hostAddress, resolvedInfo.port, resolvedInfo.attributes)?.let(registry::upsert)
    }
}

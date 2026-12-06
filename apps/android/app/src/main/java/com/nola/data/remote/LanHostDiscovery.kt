// SPDX-License-Identifier: Apache-2.0
package com.nola.data.remote

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.concurrent.Executors

data class DiscoveredLanHost(
    val id: String,
    val serviceName: String,
    val displayName: String,
    val hostId: String?,
    val origin: String,
    val port: Int,
    val tailcatAvailable: Boolean,
    val protocolVersion: String?
)

/**
 * Pure, testable parser for `_nola._tcp` mDNS/NSD discovery records.
 *
 * Security invariant: NEVER reads or trusts `access_token` or any credential from TXT records.
 * Discovery pre-fills host identity and origin only; pairing still requires explicit verification.
 */
object LanHostDiscoveryParser {
    private val HOSTNAME_LABEL_REGEX = Regex("^[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$")

    fun parse(
        serviceName: String,
        hostAddress: String?,
        port: Int,
        attributes: Map<String, ByteArray?>
    ): DiscoveredLanHost? {
        val trimmedService = serviceName.trim()
        if (trimmedService.isEmpty() || port !in 1..65535) {
            return null
        }

        val normalizedHost = normalizeHost(hostAddress) ?: return null
        if (!isAllowedLanHost(normalizedHost)) {
            return null
        }

        val origin = if (normalizedHost.contains(':')) {
            "http://[$normalizedHost]:$port"
        } else {
            "http://$normalizedHost:$port"
        }

        val hostId = decodeTxtAttribute(attributes["host_id"])
        val displayName = decodeTxtAttribute(attributes["name"]) ?: trimmedService
        val tailcatAvailable = decodeTxtAttribute(attributes["tailcat"]) == "1"
        val protocolVersion = decodeTxtAttribute(attributes["v"])

        return DiscoveredLanHost(
            id = hostId ?: trimmedService,
            serviceName = trimmedService,
            displayName = displayName,
            hostId = hostId,
            origin = origin,
            port = port,
            tailcatAvailable = tailcatAvailable,
            protocolVersion = protocolVersion
        )
    }

    private fun decodeTxtAttribute(raw: ByteArray?): String? {
        if (raw == null || raw.isEmpty()) return null
        val text = raw.toString(Charsets.UTF_8).trim()
        return text.ifEmpty { null }
    }

    private fun normalizeHost(raw: String?): String? {
        if (raw == null) return null
        var host = raw.trim()
        if (host.startsWith("/")) {
            host = host.removePrefix("/")
        }
        if (host.startsWith("[") && host.endsWith("]") && host.length > 2) {
            host = host.substring(1, host.length - 1)
        }
        val scopeIdx = host.indexOf('%')
        if (scopeIdx >= 0) {
            host = host.substring(0, scopeIdx)
        }
        host = host.trimEnd('.')
        if (host.isEmpty()) return null
        if (host.any { it.isWhitespace() || it == '/' || it == '@' || it == '?' || it == '#' }) {
            return null
        }
        return host
    }

    internal fun isAllowedLanHost(host: String): Boolean {
        val lower = host.lowercase()
        if (lower == "0.0.0.0" || lower == "::" || lower == "0:0:0:0:0:0:0:0") {
            return false
        }
        if (lower == "localhost" || lower == "localhost.localdomain" || lower.endsWith(".localhost")) {
            return false
        }
        if (lower == "::1" || lower == "0:0:0:0:0:0:0:1") {
            return false
        }

        val ipv4 = parseIpv4Octets(lower)
        if (ipv4 != null) {
            // Reject unspecified, loopback (127.0.0.0/8), and link-local/APIPA (169.254.0.0/16).
            if (ipv4[0] == 0 || ipv4[0] == 127) return false
            if (ipv4[0] == 169 && ipv4[1] == 254) return false
            // Allow RFC1918 private LAN addresses only.
            return ipv4[0] == 10 ||
                (ipv4[0] == 172 && ipv4[1] in 16..31) ||
                (ipv4[0] == 192 && ipv4[1] == 168)
        }

        if (lower.contains(':')) {
            return isAllowedPrivateIpv6(lower)
        }

        // Allow valid mDNS `.local` hostnames.
        if (lower.endsWith(".local")) {
            val labels = lower.split('.')
            return labels.size >= 2 && labels.all { HOSTNAME_LABEL_REGEX.matches(it) }
        }

        return false
    }

    private fun parseIpv4Octets(host: String): IntArray? {
        val parts = host.split('.')
        if (parts.size != 4) return null
        val octets = IntArray(4)
        for (i in 0..3) {
            val value = parts[i].toIntOrNull() ?: return null
            if (value !in 0..255) return null
            octets[i] = value
        }
        return octets
    }

    private fun isAllowedPrivateIpv6(host: String): Boolean {
        if (!host.all { it in '0'..'9' || it in 'a'..'f' || it == ':' }) {
            return false
        }
        val firstSegment = host.substringBefore(':')
        val firstGroup = firstSegment.toIntOrNull(16) ?: return false
        // Allow ULA (fc00::/7) and link-local unicast (fe80::/10).
        return firstGroup in 0xfc00..0xfdff || firstGroup in 0xfe80..0xfebf
    }
}

internal class LanHostDiscoveryRegistry {
    private val lock = Any()
    private val hostsByServiceName = LinkedHashMap<String, DiscoveredLanHost>()
    private val _hosts = MutableStateFlow<List<DiscoveredLanHost>>(emptyList())
    val hosts: StateFlow<List<DiscoveredLanHost>> = _hosts.asStateFlow()

    fun upsert(host: DiscoveredLanHost) {
        synchronized(lock) {
            hostsByServiceName[host.serviceName] = host
            publishLocked()
        }
    }

    fun removeByServiceName(serviceName: String) {
        synchronized(lock) {
            if (hostsByServiceName.remove(serviceName) != null) {
                publishLocked()
            }
        }
    }

    fun clear() {
        synchronized(lock) {
            hostsByServiceName.clear()
            _hosts.value = emptyList()
        }
    }

    private fun publishLocked() {
        _hosts.value = hostsByServiceName.values.sortedWith(
            compareBy<DiscoveredLanHost> { it.displayName.lowercase() }.thenBy { it.id }
        )
    }
}

class AndroidLanHostDiscovery(context: Context) {
    companion object {
        const val SERVICE_TYPE = "_nola._tcp."
    }

    private val appContext = context.applicationContext
    private val nsdManager = appContext.getSystemService(Context.NSD_SERVICE) as? NsdManager
    private val wifiManager = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager

    private val registry = LanHostDiscoveryRegistry()
    val hosts: StateFlow<List<DiscoveredLanHost>> = registry.hosts

    private val _isSearching = MutableStateFlow(false)
    val isSearching: StateFlow<Boolean> = _isSearching.asStateFlow()

    private val lock = Any()
    private val callbackExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "nola-nsd-discovery").apply { isDaemon = true }
    }
    private var discoveryListener: NsdManager.DiscoveryListener? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private var sessionGeneration: Long = 0L

    // API 34+ active ServiceInfoCallback registrations keyed by serviceName.
    private val activeServiceCallbacks = LinkedHashMap<String, Any>()

    // Pre-API 34 serialized resolve queue (NsdManager.resolveService rejects concurrent resolves).
    private val pendingResolveQueue = ArrayDeque<NsdServiceInfo>()
    private var resolveInFlight = false

    fun start() {
        val manager = nsdManager ?: return
        stop()

        val generation: Long
        val listener: NsdManager.DiscoveryListener
        synchronized(lock) {
            sessionGeneration += 1L
            generation = sessionGeneration
            acquireMulticastLockLocked()
            listener = createDiscoveryListener(generation)
            discoveryListener = listener
            _isSearching.value = true
        }

        try {
            manager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
        } catch (_: Throwable) {
            stop()
        }

        // Also run Rust Core UDP LAN discovery (`NOLA_DISCOVER_V1`) in parallel so hosts
        // discovered via Core UDP broadcast merge seamlessly with Android NSD mDNS results.
        if (com.nola.core.CoreRemoteHostClient.isAvailable) {
            callbackExecutor.execute {
                val discovered = runCatching {
                    com.nola.core.CoreRemoteHostClient.discoverLanHosts(timeoutMs = 1200)
                }.getOrDefault(emptyList())
                synchronized(lock) {
                    if (sessionGeneration != generation) return@execute
                }
                for (host in discovered) {
                    registry.upsert(host)
                }
            }
        }
    }

    fun stop() {
        val manager = nsdManager
        val listenerToStop: NsdManager.DiscoveryListener?
        val callbacksToUnregister: List<Any>

        synchronized(lock) {
            sessionGeneration += 1L
            listenerToStop = discoveryListener
            discoveryListener = null
            callbacksToUnregister = activeServiceCallbacks.values.toList()
            activeServiceCallbacks.clear()
            pendingResolveQueue.clear()
            resolveInFlight = false
            releaseMulticastLockLocked()
            _isSearching.value = false
        }

        registry.clear()

        if (manager != null) {
            if (listenerToStop != null) {
                try {
                    manager.stopServiceDiscovery(listenerToStop)
                } catch (_: Throwable) {
                    // Ignore already-stopped listener exceptions.
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                for (callback in callbacksToUnregister) {
                    try {
                        manager.unregisterServiceInfoCallback(callback as NsdManager.ServiceInfoCallback)
                    } catch (_: Throwable) {
                        // Ignore already-unregistered callback exceptions.
                    }
                }
            }
        }
    }

    private fun createDiscoveryListener(generation: Long): NsdManager.DiscoveryListener {
        return object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(serviceType: String) {
                synchronized(lock) {
                    if (sessionGeneration == generation) {
                        _isSearching.value = true
                    }
                }
            }

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                val isActive = synchronized(lock) { sessionGeneration == generation }
                if (!isActive) return
                if (!serviceInfo.serviceType.contains("_nola._tcp")) return
                resolveService(serviceInfo, generation)
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                val serviceName = serviceInfo.serviceName ?: return
                val callbackToUnregister: Any? = synchronized(lock) {
                    if (sessionGeneration != generation) return
                    pendingResolveQueue.removeAll { it.serviceName == serviceName }
                    activeServiceCallbacks.remove(serviceName)
                }
                if (callbackToUnregister != null &&
                    Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
                ) {
                    try {
                        nsdManager?.unregisterServiceInfoCallback(
                            callbackToUnregister as NsdManager.ServiceInfoCallback
                        )
                    } catch (_: Throwable) {
                        // Ignore unregister races.
                    }
                }
                registry.removeByServiceName(serviceName)
            }

            override fun onDiscoveryStopped(serviceType: String) {
                synchronized(lock) {
                    if (sessionGeneration == generation) {
                        _isSearching.value = false
                    }
                }
            }

            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
                stop()
            }

            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {
                stop()
            }
        }
    }

    private fun resolveService(serviceInfo: NsdServiceInfo, generation: Long) {
        val manager = nsdManager ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val serviceName = serviceInfo.serviceName ?: return
            val callback = object : NsdManager.ServiceInfoCallback {
                override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {
                    synchronized(lock) {
                        if (activeServiceCallbacks[serviceName] === this) {
                            activeServiceCallbacks.remove(serviceName)
                        }
                    }
                }

                override fun onServiceUpdated(resolvedInfo: NsdServiceInfo) {
                    val isActive = synchronized(lock) { sessionGeneration == generation }
                    if (!isActive) return
                    handleResolvedService(resolvedInfo)
                }

                override fun onServiceLost() {
                    val isActive = synchronized(lock) { sessionGeneration == generation }
                    if (!isActive) return
                    registry.removeByServiceName(serviceName)
                }

                override fun onServiceInfoCallbackUnregistered() {
                    synchronized(lock) {
                        if (activeServiceCallbacks[serviceName] === this) {
                            activeServiceCallbacks.remove(serviceName)
                        }
                    }
                }
            }
            val previous: Any? = synchronized(lock) {
                if (sessionGeneration != generation) return
                activeServiceCallbacks.put(serviceName, callback)
            }
            if (previous != null) {
                try {
                    manager.unregisterServiceInfoCallback(previous as NsdManager.ServiceInfoCallback)
                } catch (_: Throwable) {
                    // Ignore unregister races.
                }
            }
            try {
                manager.registerServiceInfoCallback(serviceInfo, callbackExecutor, callback)
            } catch (_: Throwable) {
                synchronized(lock) {
                    if (activeServiceCallbacks[serviceName] === callback) {
                        activeServiceCallbacks.remove(serviceName)
                    }
                }
            }
        } else {
            val nextToResolve: NsdServiceInfo? = synchronized(lock) {
                if (sessionGeneration != generation) return
                pendingResolveQueue.removeAll { it.serviceName == serviceInfo.serviceName }
                pendingResolveQueue.addLast(serviceInfo)
                if (resolveInFlight) {
                    null
                } else {
                    resolveInFlight = true
                    pendingResolveQueue.removeFirst()
                }
            }
            if (nextToResolve != null) {
                resolveLegacy(nextToResolve, generation)
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun resolveLegacy(serviceInfo: NsdServiceInfo, generation: Long) {
        val manager = nsdManager ?: return
        try {
            manager.resolveService(
                serviceInfo,
                object : NsdManager.ResolveListener {
                    override fun onResolveFailed(failedInfo: NsdServiceInfo, errorCode: Int) {
                        pumpNextLegacyResolve(generation)
                    }

                    override fun onServiceResolved(resolvedInfo: NsdServiceInfo) {
                        val isActive = synchronized(lock) { sessionGeneration == generation }
                        if (isActive) {
                            handleResolvedService(resolvedInfo)
                        }
                        pumpNextLegacyResolve(generation)
                    }
                }
            )
        } catch (_: Throwable) {
            pumpNextLegacyResolve(generation)
        }
    }

    private fun pumpNextLegacyResolve(generation: Long) {
        val next: NsdServiceInfo? = synchronized(lock) {
            if (sessionGeneration != generation) {
                resolveInFlight = false
                return
            }
            val candidate = pendingResolveQueue.removeFirstOrNull()
            if (candidate == null) {
                resolveInFlight = false
            }
            candidate
        }
        if (next != null) {
            resolveLegacy(next, generation)
        }
    }

    private fun handleResolvedService(resolvedInfo: NsdServiceInfo) {
        val hostAddress: String? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            resolvedInfo.hostAddresses
                .mapNotNull { it.hostAddress }
                .firstOrNull { LanHostDiscoveryParser.isAllowedLanHost(it) }
                ?: resolvedInfo.hostAddresses.firstOrNull()?.hostAddress
        } else {
            @Suppress("DEPRECATION")
            resolvedInfo.host?.hostAddress
        }
        val parsed = LanHostDiscoveryParser.parse(
            serviceName = resolvedInfo.serviceName.orEmpty(),
            hostAddress = hostAddress,
            port = resolvedInfo.port,
            attributes = resolvedInfo.attributes
        ) ?: return
        registry.upsert(parsed)
    }

    private fun acquireMulticastLockLocked() {
        try {
            val lockObj = wifiManager?.createMulticastLock("nola-lan-host-discovery")
            lockObj?.setReferenceCounted(false)
            lockObj?.acquire()
            multicastLock = lockObj
        } catch (_: Throwable) {
            multicastLock = null
        }
    }

    private fun releaseMulticastLockLocked() {
        try {
            if (multicastLock?.isHeld == true) {
                multicastLock?.release()
            }
        } catch (_: Throwable) {
            // Ignore lock release failures.
        } finally {
            multicastLock = null
        }
    }
}

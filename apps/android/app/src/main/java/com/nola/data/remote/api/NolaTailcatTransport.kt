package com.nola.data.remote.api

import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.lifecycle.*
import com.nola.core.NolaJson
import com.nola.core.bool
import com.nola.core.long
import com.nola.core.str
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.local.security.SecureTokenStore
import dagger.hilt.android.qualifiers.ApplicationContext
import io.ktor.client.HttpClient
import io.ktor.client.call.body
import io.ktor.client.plugins.HttpSend
import io.ktor.client.plugins.plugin
import io.ktor.client.request.HttpRequestBuilder
import io.ktor.client.request.get
import java.io.IOException
import java.net.ConnectException
import java.net.URI
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*

private val NATIVE_TAILCAT_ERRORS = mapOf(
    "encrypted Nola Host inspection failed" to "native_host_inspection",
    "encrypted Nola Host inspection failed (dns)" to "native_host_dns",
    "encrypted Nola Host inspection failed (certificate)" to "native_host_certificate",
    "encrypted Nola Host inspection failed (permission)" to "native_host_permission",
    "encrypted Nola Host inspection failed (timeout)" to "native_host_timeout",
    "encrypted Nola Host inspection failed (network)" to "native_host_network",
    "remote Host inspection refused" to "native_host_refused",
    "local transport endpoint unavailable" to "native_listener",
    "invalid or non-PSK Tailcat address" to "invalid_grant_address",
    "transport startup cancelled" to "native_cancelled",
)
private val KNOWN_STAGES = setOf("metadata", "grant", "native_connect", "local_endpoint")
private const val TAILCAT_PATH = "/api/mobile/transport/tailcat"
private const val SUSPENDED_MSG = "Tailcat transport is suspended until foreground"

internal fun tailcatStartupErrorCode(error: Exception, stage: String): String {
    if (error is java.lang.NoSuchMethodException) return "sdk_binding"
    if (error is WebHostStatusException && !error.errorCode.isNullOrBlank()) return error.errorCode
    if (stage == "metadata" && error.message == "Host identity changed") return "transport_host_identity_mismatch"
    NATIVE_TAILCAT_ERRORS[(error as? java.lang.reflect.InvocationTargetException)?.targetException?.message]?.let { return it }
    return "${stage.takeIf { it in KNOWN_STAGES } ?: "startup"}:${error.javaClass.simpleName}"
}

private fun originOf(url: String): String? = runCatching {
    URI(url).let { URI(it.scheme, null, it.host, it.port, null, null, null).toString() }
}.getOrNull()

internal val tailcatRoutedRequest = io.ktor.util.AttributeKey<Boolean>("NolaTailcatRoutedRequest")

internal class TailcatConnectionException(val code: String, detail: String = "Tailcat connection failed ($code)") : IOException(detail)

internal interface TailcatNativeSession {
    fun publicKey(): String
    fun connect(address: String, host: String, extra: String, timeoutMs: Long): String
    fun close()
}

internal interface TailcatNativeRuntime {
    val available: Boolean
    fun setAndroidNetworkInterfaces(snapshot: String)
    fun newSession(): TailcatNativeSession
}

internal data class TailcatHostSettings(val baseUrl: String, val token: String, val hostId: String, val certificateSha256: String)

private class ReflectiveTailcatNativeRuntime(private val classLoader: ClassLoader?) : TailcatNativeRuntime {
    private val nativeClass by lazy { runCatching { Class.forName("nolatailcat.Nolatailcat", false, classLoader) }.getOrNull() }
    override val available: Boolean get() = nativeClass != null && (classLoader as? dalvik.system.BaseDexClassLoader)?.findLibrary("gojni") != null
    override fun setAndroidNetworkInterfaces(snapshot: String) {
        val cls = nativeClass ?: return
        runCatching { cls.getMethod("setAndroidNetworkInterfaces", String::class.java).invoke(null, snapshot) }
    }
    override fun newSession(): TailcatNativeSession {
        val raw = runCatching { requireNotNull(nativeClass!!.getMethod("newSession").invoke(null)) }.getOrElse { throw IOException("Tailcat SDK unavailable") }
        return object : TailcatNativeSession {
            override fun publicKey(): String = raw.javaClass.getMethod("publicKey").invoke(raw) as String
            override fun connect(address: String, host: String, extra: String, timeoutMs: Long): String =
                raw.javaClass.getMethod("connect", String::class.java, String::class.java, String::class.java, Long::class.javaPrimitiveType)
                    .invoke(raw, address, host, extra, timeoutMs) as String
            override fun close() { raw.javaClass.getMethod("close").invoke(raw) }
        }
    }
}

@Singleton
class NolaTailcatTransport internal constructor(
    private val direct: HttpClient,
    private val readSettings: suspend () -> TailcatHostSettings,
    private val settingsChanges: Flow<TailcatHostSettings>,
    private val networkInterfaces: TailcatNetworkMonitor,
    private val nativeRuntime: TailcatNativeRuntime,
    private val nowMs: () -> Long,
    private val observeLifecycle: Boolean,
    private val networkRefreshDebounceMs: Long,
    initialForeground: Boolean,
    private val runtime: AndroidApplicationRuntime? = null,
    private val secureTokenStore: SecureTokenStore? = null,
) {
    @Inject
    constructor(
        direct: HttpClient,
        preferences: PreferenceDataStore,
        runtime: AndroidApplicationRuntime,
        secureTokenStore: SecureTokenStore,
        @ApplicationContext context: Context,
    ) : this(
        direct = direct,
        readSettings = {
            TailcatHostSettings(preferences.webHostBaseUrl.first(), preferences.webHostToken.first(), preferences.webHostIdentity.first(), preferences.webHostCertificateSha256.first())
        },
        settingsChanges = combine(preferences.webHostBaseUrl, preferences.webHostToken, preferences.webHostIdentity, preferences.webHostCertificateSha256) { b, t, h, p ->
            TailcatHostSettings(b, t, h, p)
        },
        networkInterfaces = TailcatNetworkInterfaces(context.applicationContext),
        nativeRuntime = ReflectiveTailcatNativeRuntime(NolaTailcatTransport::class.java.classLoader),
        nowMs = System::currentTimeMillis, observeLifecycle = true, networkRefreshDebounceMs = 250L, initialForeground = initialProcessForegroundState(),
        runtime = runtime,
        secureTokenStore = secureTokenStore,
    )

    @Volatile private var foreground = initialForeground
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private data class EndpointLease(val endpoint: String, val expiresAtMs: Long, val durationMs: Long)
    private data class Configuration(val origin: String, val token: String, val host: String)
    private data class TransientPairing(val origin: String, val token: String, val host: String, val pin: String)

    private class Entry(val configuration: Configuration, val native: TailcatNativeSession) {
        @Volatile var startupStage = "metadata"
        lateinit var ready: Deferred<EndpointLease>
        @Volatile var lease: String? = null
        @Volatile var resolvedEndpoint: String? = null
        @Volatile var expiresAtMs: Long = Long.MAX_VALUE
        @Volatile var leaseDurationMs: Long = 0L
        @Volatile var renewUnsupported = false
        @Volatile var renewInFlight = false
        @Volatile var lastRenewAttemptMs = 0L
    }

    private val entries = ConcurrentHashMap<String, Entry>()
    private val relayMutex = Mutex()
    private val relayTunnels = mutableMapOf<String, AndroidApplicationRuntime.RelayClientTunnelInfo>()
    private val guard = Any()
    @Volatile private var networkSnapshot: String? = null
    @Volatile private var transientPairing: TransientPairing? = null
    private var networkRefreshJob: Job? = null
    val available: Boolean get() = nativeRuntime.available

    init {
        scope.launch {
            settingsChanges.collect { v ->
                val current = originOf(normalizeWebHostBaseUrl(v.baseUrl))
                val draft = transientPairing
                val obsolete = synchronized(guard) {
                    entries.values.filter { e ->
                        val matchesDraft = draft != null && e.configuration.origin == draft.origin && e.configuration.token == draft.token &&
                            (draft.host.isEmpty() || e.configuration.host == draft.host) && draft.pin.isEmpty()
                        !matchesDraft && (e.configuration.origin != current || e.configuration.token != v.token || e.configuration.host != v.hostId || v.certificateSha256.isNotEmpty())
                    }.also { list -> list.forEach { entries.remove(it.configuration.origin, it) } }
                }
                obsolete.forEach { it.ready.cancel(); close(it) }
            }
        }
        if (observeLifecycle) {
            Handler(Looper.getMainLooper()).post {
                val lifecycle = ProcessLifecycleOwner.get().lifecycle
                foreground = lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
                if (!foreground) park() else if (available) scope.launch { runCatching { refreshNetworkInterfaces(observe = true) } }
                lifecycle.addObserver(object : DefaultLifecycleObserver {
                    override fun onStart(owner: LifecycleOwner) {
                        foreground = true
                        AndroidHostReadGate.clearOfflineCooldown()
                        if (available) scope.launch { runCatching { refreshNetworkInterfaces(observe = true) } }
                    }
                    override fun onStop(owner: LifecycleOwner) = park()
                })
            }
        }
    }

    suspend fun <T> withDraftPairing(baseUrl: String, token: String, hostId: String?, certificateSha256: String = "", block: suspend () -> T): T {
        val uri = runCatching { URI(normalizeWebHostBaseUrl(baseUrl)) }.getOrNull()
        val origin = uri?.let { URI(it.scheme, null, it.host, it.port, null, null, null).toString() }
        val draft = if (origin != null && (uri.path.isNullOrEmpty() || uri.path == "/") && token.isNotBlank()) {
            TransientPairing(origin, token.trim(), hostId.orEmpty().trim(), certificateSha256.trim())
        } else null
        val previous = transientPairing
        val existing = origin?.let { synchronized(guard) { entries[it] } }
        transientPairing = draft
        var succeeded = false
        try { return block().also { succeeded = true } } finally {
            transientPairing = previous
            if (!succeeded && draft != null) {
                val leaked = synchronized(guard) {
                    entries[draft.origin]?.takeIf { cur ->
                        cur !== existing && cur.configuration.origin == draft.origin && cur.configuration.token == draft.token &&
                            (draft.host.isEmpty() || cur.configuration.host == draft.host)
                    }?.also { entries.remove(draft.origin, it) }
                }
                if (leaked != null) { leaked.ready.cancel(); close(leaked) }
            }
        }
    }

    private fun scheduleNetworkRefresh() = synchronized(guard) {
        if (!foreground) return
        AndroidHostReadGate.clearOfflineCooldown()
        networkRefreshJob?.cancel()
        networkRefreshJob = scope.launch {
            if (networkRefreshDebounceMs > 0) delay(networkRefreshDebounceMs)
            runCatching { refreshNetworkInterfaces(observe = false) }
        }
    }

    internal suspend fun refreshNetworkInterfaces(observe: Boolean, initial: Boolean = false) {
        synchronized(guard) {
            if (!foreground) throw TailcatConnectionException("transport_suspended", SUSPENDED_MSG)
            if (observe) networkInterfaces.start { scheduleNetworkRefresh() }
        }
        val snapshot = try { networkInterfaces.snapshot() }
        catch (c: CancellationException) { throw c }
        catch (_: Exception) { if (networkSnapshot == null && initial) throw IOException("Android Tailcat network interfaces unavailable"); return }
        if (snapshot == "[]" && networkSnapshot != null) return
        try {
            synchronized(guard) {
                if (!foreground) throw TailcatConnectionException("transport_suspended", SUSPENDED_MSG)
                if (networkSnapshot != snapshot) { nativeRuntime.setAndroidNetworkInterfaces(snapshot); networkSnapshot = snapshot }
            }
        } catch (c: CancellationException) { throw c }
        catch (s: TailcatConnectionException) { throw s }
        catch (_: Exception) { if (networkSnapshot == null && initial) throw IOException("Android Tailcat network interfaces unavailable") }
    }

    internal fun park() {
        val pending = synchronized(guard) {
            foreground = false; networkRefreshJob?.cancel(); networkRefreshJob = null; networkInterfaces.stop()
            entries.values.filter { !it.ready.isCompleted }.also { list -> list.forEach { entries.remove(it.configuration.origin, it) } }
        }
        pending.forEach { it.ready.cancel(); scope.launch { close(it) } }
    }

    internal fun resumeForTest() { synchronized(guard) { foreground = true } }

    fun route(client: HttpClient): HttpClient {
        client.plugin(HttpSend).intercept { request ->
            val originalOrigin = originOf(request.url.buildString())
            val endpoint = withContext(Dispatchers.IO) { endpoint(request) }
            if (endpoint != null) {
                request.attributes.put(tailcatRoutedRequest, true)
                val target = URI(endpoint)
                request.url.protocol = io.ktor.http.URLProtocol.HTTP; request.url.host = target.host; request.url.port = target.port
            }
            try { execute(request) } catch (e: Exception) {
                if (e is CancellationException) throw e
                if (endpoint != null && originalOrigin != null && (e is IOException || AndroidHostReadGate.isOfflineException(e))) {
                    invalidateEndpoint(originalOrigin, endpoint)
                }
                throw e
            }
        }
        return client
    }

    internal suspend fun useVerifiedRelay(info: AndroidApplicationRuntime.RelayClientTunnelInfo) = relayMutex.withLock {
        val previous = relayTunnels.put(info.logicalOrigin, info)
        if (previous != null) discardUnpairedRelay(previous)
    }

    internal fun discardUnpairedRelay(info: AndroidApplicationRuntime.RelayClientTunnelInfo) {
        // Core can return the current tunnel for a repeated invitation. Never stop it on a failed retry.
        scope.launch {
            relayMutex.withLock {
                if (relayTunnels[info.logicalOrigin]?.tunnelId != info.tunnelId) {
                    runtime?.stopRelayClientTunnel(info.tunnelId)
                }
            }
        }
    }

    internal suspend fun forgetRelayTunnel(logicalOrigin: String) {
        val key = originOf(logicalOrigin) ?: return
        relayMutex.withLock { relayTunnels.remove(key) }?.let(::discardUnpairedRelay)
    }

    private suspend fun invalidateEndpoint(origin: String, endpoint: String) {
        relayMutex.withLock {
            if (relayTunnels[origin]?.localOrigin == endpoint) relayTunnels.remove(origin) else null
        }?.let(::discardUnpairedRelay)
        val removed = synchronized(guard) { entries[origin]?.takeIf { it.resolvedEndpoint == endpoint }?.also { entries.remove(origin, it) } }
        if (removed != null) scope.launch { close(removed) }
    }

    private suspend fun postTailcat(baseOrigin: String, token: String, payload: JsonObject): JsonObject =
        postEncryptedWebHostRequest(direct, "$baseOrigin$TAILCAT_PATH", token, payload, maximumResponseBytes = 65536)

    private fun maybeScheduleLeaseRenewal(entry: Entry, now: Long) {
        if (entry.lease == null || entry.renewUnsupported || entry.leaseDurationMs <= 0L) return
        if (entry.expiresAtMs - now > minOf(300_000L, maxOf(45_000L, entry.leaseDurationMs / 4))) return
        val start = synchronized(guard) {
            if (entry.renewInFlight || entry.renewUnsupported || now - entry.lastRenewAttemptMs < 15_000L) false
            else { entry.renewInFlight = true; entry.lastRenewAttemptMs = now; true }
        }
        if (start) scope.launch { renewLease(entry) }
    }

    private suspend fun renewLease(entry: Entry) {
        try {
            val leaseId = entry.lease ?: return
            val requestedAt = nowMs()
            val payload = buildJsonObject { put("operation", "renew"); put("leaseId", leaseId) }
            val active = entry.resolvedEndpoint
            val response = withTimeout(10_000) {
                if (!active.isNullOrBlank() && active != entry.configuration.origin) {
                    runCatching { postTailcat(active, entry.configuration.token, payload) }
                        .getOrElse { postTailcat(entry.configuration.origin, entry.configuration.token, payload) }
                } else postTailcat(entry.configuration.origin, entry.configuration.token, payload)
            }
            val host = response.str("hostId")
            if (host != null && entry.configuration.host.isNotEmpty()) require(host == entry.configuration.host)
            val seconds = response.long("expiresIn") ?: error("Missing transport expiry")
            require(seconds in 31..1200)
            val updatedLease = response.str("leaseId")?.takeIf { it.isNotBlank() }
            synchronized(guard) {
                if (updatedLease != null) entry.lease = updatedLease
                entry.leaseDurationMs = seconds * 1000L; entry.expiresAtMs = requestedAt + seconds * 1000L
            }
        } catch (c: CancellationException) { throw c }
        catch (s: WebHostStatusException) {
            if ((s.statusCode == 400 && s.errorCode == "unknown_transport_operation") || s.statusCode == 404) entry.renewUnsupported = true
        } catch (_: Exception) {
        } finally { synchronized(guard) { entry.renewInFlight = false } }
    }

    internal suspend fun endpoint(request: HttpRequestBuilder): String? {
        val urlString = request.url.buildString()
        if (request.url.protocol.name != "http") return null
        val actual = URI(urlString)
        val actualOrigin = originOf(urlString) ?: return null
        val hostLower = actual.host?.lowercase().orEmpty()
        if (hostLower.startsWith("relay-") && hostLower.endsWith(".localhost")) {
            // A cold reconnect must not repopulate the cache after a concurrent removal.
            return relayMutex.withLock {
                relayTunnels[actualOrigin]?.let { return@withLock it.localOrigin }
                val pairingUrl = secureTokenStore?.readRelayPairingUrl(actualOrigin)
                    ?: throw IOException("Missing saved relay pairing credentials")
                val started = runtime?.startRelayClientTunnel(pairingUrl)
                    ?: throw IOException("Relay runtime unavailable")
                if (started.logicalOrigin != actualOrigin) {
                    discardUnpairedRelay(started)
                    throw IOException("Saved relay destination changed")
                }
                relayTunnels[actualOrigin] = started
                started.localOrigin
            }
        }
        if (!available) return null
        if (!actual.rawPath.startsWith("/api/mobile/")) return null
        val draft = transientPairing
        val cfg = if (draft != null && draft.origin == actualOrigin && draft.pin.isEmpty()) {
            Configuration(draft.origin, draft.token, draft.host)
        } else {
            val saved = readSettings()
            val base = normalizeWebHostBaseUrl(saved.baseUrl)
            val origin = originOf(base) ?: return null
            val baseUri = URI(base); val originUri = URI(origin)
            if ((!baseUri.path.isNullOrEmpty() && baseUri.path != "/") || actual.scheme != "http" || actual.host != originUri.host ||
                actual.port != originUri.port || saved.certificateSha256.isNotEmpty() || saved.token.isEmpty() || saved.hostId.isEmpty()
            ) return null
            Configuration(origin, saved.token, saved.hostId)
        }
        val ts = request.headers["X-Nola-Mobile-Timestamp"]?.toLongOrNull() ?: return null
        val nonce = request.headers["X-Nola-Mobile-Nonce"] ?: return null
        val digest = request.headers["X-Nola-Mobile-Body-SHA256"] ?: return null
        val expected = mobileAuthProof(cfg.token, request.method.value, urlString, ts, nonce, digest)
        if (!MessageDigest.isEqual(expected.toByteArray(), request.headers["X-Nola-Mobile-Auth"].orEmpty().toByteArray())) return null
        if (!foreground) throw TailcatConnectionException("transport_suspended", SUSPENDED_MSG)
        if (networkSnapshot == null) refreshNetworkInterfaces(observe = true, initial = true)

        val origin = cfg.origin
        for (attempt in 0 until 2) {
            var previous: Entry? = null
            val entry = synchronized(guard) {
                entries[origin]?.takeIf { it.configuration == cfg && !it.ready.isCancelled } ?: run {
                    previous = entries.remove(origin)
                    Entry(cfg, nativeRuntime.newSession()).also { created ->
                        created.ready = scope.async(start = CoroutineStart.LAZY) { connect(created) }
                        entries[origin] = created
                    }
                }
            }
            previous?.let { close(it) }
            val ready = try { entry.ready.await() }
            catch (_: CancellationException) { currentCoroutineContext().ensureActive(); throw TailcatConnectionException("transport_suspended", SUSPENDED_MSG) }
            catch (e: Exception) {
                synchronized(guard) { entries.remove(origin, entry) }; close(entry)
                val code = tailcatStartupErrorCode(e, entry.startupStage)
                throw TailcatConnectionException(code, "Tailcat connection failed ($code)")
            }
            if (entries[origin] !== entry) throw IOException("Host transport configuration changed")
            val now = nowMs()
            if (entry.expiresAtMs <= now + 30_000L) {
                if (synchronized(guard) { entries.remove(origin, entry) }) close(entry)
                if (attempt == 0) continue
                throw TailcatConnectionException("tailcat_lease_expired", "Tailcat connection expired")
            }
            if (ready.endpoint != cfg.origin) maybeScheduleLeaseRenewal(entry, now)
            return ready.endpoint.takeIf { it != cfg.origin }
        }
        throw TailcatConnectionException("tailcat_lease_expired", "Tailcat connection expired")
    }

    private suspend fun connect(entry: Entry): EndpointLease {
        val cfg = entry.configuration
        val status = NolaJson.Default.parseToJsonElement(withTimeout(8_000) { direct.get("${cfg.origin}/api/web/session").body<String>() }).jsonObject
        val sessionHostId = status.str("hostId").orEmpty()
        if (cfg.host.isNotEmpty()) require(sessionHostId == cfg.host) { "Host identity changed" } else require(sessionHostId.isNotEmpty()) { "Missing host identity" }
        val effectiveHostId = cfg.host.ifEmpty { sessionHostId }
        if (!(status.bool("tailcatAvailable") ?: error("Missing transport capability"))) {
            entry.expiresAtMs = Long.MAX_VALUE; entry.leaseDurationMs = 0L
            return EndpointLease(cfg.origin, Long.MAX_VALUE, 0L)
        }
        entry.startupStage = "grant"
        val public = entry.native.publicKey()
        val requestedAt = nowMs()
        val grant = postTailcat(cfg.origin, cfg.token, buildJsonObject {
            put("operation", "connect"); put("expectedHostId", effectiveHostId); put("clientPublicKey", public)
        })
        require(grant.str("hostId") == effectiveHostId)
        entry.lease = grant.str("leaseId") ?: error("Missing transport lease")
        val address = grant.str("address") ?: error("Missing transport grant")
        val seconds = grant.long("expiresIn") ?: error("Missing transport expiry")
        require(seconds in 31..1200)
        entry.startupStage = "native_connect"
        val local = withContext(Dispatchers.IO) { entry.native.connect(address, effectiveHostId, "", 30_000L) }
        entry.startupStage = "local_endpoint"
        val uri = URI(local); require(uri.scheme == "http" && uri.host == "127.0.0.1" && uri.port > 0)
        currentCoroutineContext().ensureActive()
        val durationMs = seconds * 1000L; val expiresAt = requestedAt + durationMs
        entry.resolvedEndpoint = local; entry.leaseDurationMs = durationMs; entry.expiresAtMs = expiresAt
        return EndpointLease(local, expiresAt, durationMs)
    }

    private suspend fun close(entry: Entry) = withContext(NonCancellable + Dispatchers.IO) {
        runCatching { entry.native.close() }
        entry.lease?.also { entry.lease = null }?.let { lease ->
            runCatching { withTimeout(6_000) { postTailcat(entry.configuration.origin, entry.configuration.token, buildJsonObject { put("operation", "close"); put("leaseId", lease) }) } }
        }
    }

    companion object {
        private fun initialProcessForegroundState(): Boolean = runCatching {
            if (Looper.myLooper() == Looper.getMainLooper()) ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED) else true
        }.getOrDefault(true)
    }
}

package com.nola.data.remote.api

import com.nola.core.NolaJson
import io.ktor.client.HttpClient
import io.ktor.client.engine.cio.CIO
import io.ktor.client.plugins.contentnegotiation.ContentNegotiation
import io.ktor.client.plugins.HttpTimeout
import io.ktor.client.plugins.logging.LogLevel
import io.ktor.client.plugins.logging.Logging
import io.ktor.serialization.kotlinx.json.json
import java.security.KeyStore
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.inject.Inject
import javax.inject.Singleton
import javax.net.ssl.TrustManagerFactory
import javax.net.ssl.X509TrustManager

internal fun normalizeCertificateSha256(value: String?): String? {
    val trimmed = value.orEmpty().trim()
    val withoutPrefix = if (trimmed.startsWith("sha256/", ignoreCase = true)) {
        trimmed.drop(7)
    } else {
        trimmed
    }
    val normalized = withoutPrefix
        .filterNot { it == ':' || it.isWhitespace() }
        .lowercase()
    if (normalized.isEmpty()) return ""
    return normalized.takeIf { it.length == 64 && it.all(Char::isHexDigit) }
}

private fun Char.isHexDigit(): Boolean = this in '0'..'9' || this in 'a'..'f' || this in 'A'..'F'

@Singleton
class WebHostHttpClientFactory @Inject constructor(
    private val sharedClient: HttpClient,
    private val tailcat: NolaTailcatTransport? = null
) {
    internal val tailcatAvailable: Boolean get() = tailcat?.available == true
    private val routedSharedClient by lazy { tailcat?.route(sharedClient.config {}) ?: sharedClient }
    private val clientCacheLock = Any()
    private val pinnedClients = LinkedHashMap<String, HttpClient>(MAX_CACHED_CLIENTS + 1, 0.75f, true)
    private val controlClients = LinkedHashMap<String, HttpClient>(MAX_CACHED_CLIENTS + 1, 0.75f, true)

    fun clientFor(hostBaseUrl: String, certificateSha256: String): HttpClient {
        require(isAllowedWebHostTransport(hostBaseUrl)) {
            "Public Web Host addresses require HTTPS; HTTP is limited to a private local network"
        }
        val pin = normalizeCertificateSha256(certificateSha256)
            ?: throw IllegalArgumentException("Invalid SHA-256 certificate fingerprint")
        if (pin.isEmpty()) return routedSharedClient
        require(hostBaseUrl.trim().startsWith("https://", ignoreCase = true)) {
            "Certificate pinning requires an HTTPS Web Host URL"
        }
        val cacheKey = "${hostBaseUrl.trim().lowercase()}\u0000$pin"
        return getOrCreateBoundedClient(pinnedClients, cacheKey) {
            createPinnedClient(pin, allowSelfSignedPin = isLocalOrPrivateWebHost(hostBaseUrl))
        }
    }

    /**
     * Returns a client with an independent CIO engine for control-plane calls.
     *
     * A long-lived SSE response must never own the connection pool needed to
     * cancel that same run. Keeping cancellation, permission and steering
     * requests on a separate engine also makes this invariant hold in tests
     * and in constrained mobile networks where a route may expose only one
     * reusable HTTP/1.1 connection at a time.
     */
    fun controlClientFor(hostBaseUrl: String, certificateSha256: String): HttpClient {
        require(isAllowedWebHostTransport(hostBaseUrl)) {
            "Public Web Host addresses require HTTPS; HTTP is limited to a private local network"
        }
        val pin = normalizeCertificateSha256(certificateSha256)
            ?: throw IllegalArgumentException("Invalid SHA-256 certificate fingerprint")
        if (pin.isNotEmpty()) {
            require(hostBaseUrl.trim().startsWith("https://", ignoreCase = true)) {
                "Certificate pinning requires an HTTPS Web Host URL"
            }
        }
        val cacheKey = "${hostBaseUrl.trim().lowercase()}\u0000$pin"
        return getOrCreateBoundedClient(controlClients, cacheKey) {
            createClient(
                certificateSha256 = pin.takeIf(String::isNotEmpty),
                allowSelfSignedPin = isLocalOrPrivateWebHost(hostBaseUrl),
            )
        }
    }

    private fun getOrCreateBoundedClient(
        cache: LinkedHashMap<String, HttpClient>,
        cacheKey: String,
        create: () -> HttpClient,
    ): HttpClient {
        var evicted: List<HttpClient> = emptyList()
        val client = synchronized(clientCacheLock) {
            cache[cacheKey]?.let { return@synchronized it }
            val created = create()
            cache[cacheKey] = created
            if (cache.size > MAX_CACHED_CLIENTS) {
                val toClose = mutableListOf<HttpClient>()
                val iterator = cache.entries.iterator()
                while (cache.size > MAX_CACHED_CLIENTS && iterator.hasNext()) {
                    val oldest = iterator.next()
                    if (oldest.key == cacheKey) continue
                    iterator.remove()
                    toClose += oldest.value
                }
                evicted = toClose
            }
            created
        }
        evicted.forEach { runCatching { it.close() } }
        return client
    }

    fun closeCachedClients() {
        val toClose = synchronized(clientCacheLock) {
            val all = pinnedClients.values.toList() + controlClients.values.toList()
            pinnedClients.clear()
            controlClients.clear()
            all
        }
        toClose.forEach { runCatching { it.close() } }
    }

    private companion object {
        const val MAX_CACHED_CLIENTS = 4
    }

    private fun createPinnedClient(certificateSha256: String, allowSelfSignedPin: Boolean): HttpClient =
        createClient(certificateSha256, allowSelfSignedPin)

    private fun createClient(certificateSha256: String?, allowSelfSignedPin: Boolean = false): HttpClient = HttpClient(CIO) {
        followRedirects = false
        install(HttpTimeout) {
            requestTimeoutMillis = 30_000
            connectTimeoutMillis = 10_000
            socketTimeoutMillis = 60_000
        }
        if (certificateSha256 != null) {
            engine {
                https {
                    trustManager = PinnedCertificateTrustManager(
                        expectedSha256 = certificateSha256,
                        allowSelfSignedPin = allowSelfSignedPin,
                    )
                }
            }
        }
        install(ContentNegotiation) {
            json(NolaJson.LenientHttp)
        }
        install(Logging) {
            level = LogLevel.INFO
            sanitizeHeader { header ->
                header.equals("X-Nola-Handoff-Key", ignoreCase = true) ||
                    header.equals("Authorization", ignoreCase = true) ||
                    header.equals("X-Nola-Mobile-Auth", ignoreCase = true)
            }
        }
    }.let { client -> if (certificateSha256 == null) tailcat?.route(client) ?: client else client }
}

internal class PinnedCertificateTrustManager(
    expectedSha256: String,
    private val allowSelfSignedPin: Boolean = false,
) : X509TrustManager {
    private val expected = expectedSha256.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
    private val platformTrustManager: X509TrustManager = TrustManagerFactory
        .getInstance(TrustManagerFactory.getDefaultAlgorithm())
        .apply { init(null as KeyStore?) }
        .trustManagers
        .filterIsInstance<X509TrustManager>()
        .single()

    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {
        val certificates = chain?.takeIf { it.isNotEmpty() }
            ?: throw CertificateException("Client certificate chain is empty")
        platformTrustManager.checkClientTrusted(certificates, authType.orEmpty())
    }

    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
        val certificates = chain?.takeIf { it.isNotEmpty() }
            ?: throw CertificateException("Server certificate chain is empty")
        val leaf = certificates.first()
        val actual = MessageDigest.getInstance("SHA-256").digest(leaf.encoded)
        if (!MessageDigest.isEqual(expected, actual)) {
            throw CertificateException("Web Host certificate fingerprint does not match the paired certificate")
        }
        if (allowSelfSignedPin) {
            leaf.checkValidity()
        } else {
            platformTrustManager.checkServerTrusted(certificates, authType.orEmpty())
        }
    }

    override fun getAcceptedIssuers(): Array<X509Certificate> = platformTrustManager.acceptedIssuers
}

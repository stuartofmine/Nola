package com.nola.ui.screen.models

import android.content.Context
import com.nola.R
import com.nola.core.ErrorCategory
import com.nola.data.remote.dto.AgentSettingsResponse
import com.nola.data.remote.dto.HOST_PERMISSION_PROTOCOL_VERSION
import com.nola.data.remote.api.normalizeWebHostBaseUrl
import com.nola.data.remote.api.isAllowedWebHostTransport
import java.net.URI
import java.util.Base64
import kotlinx.serialization.json.*

// Only classify the invitation here. Core verifies the signed ticket, role and expiry
// when the user explicitly connects. Never navigate to the QR's URL or log its contents.
internal sealed interface MobileInvitation {
    class Ready(val link: String, val room: String, val number: String) : MobileInvitation

    enum class Failure(val message: Int) : MobileInvitation {
        Invalid(R.string.models_host_invite_invalid),
        Worker(R.string.models_host_invite_worker),
        Expired(R.string.models_host_invite_expired),
    }

    companion object {
        private val roomPattern = Regex("[a-z2-7]{52}")
        private val mobileDevice = Regex("mob_[a-f0-9]{12}")
        private val base64Url = Regex("[A-Za-z0-9_-]+")
        private val keys = setOf("v", "r", "ct", "pk", "psk", "relays", "probe_ms")

        fun read(text: String): MobileInvitation {
            if (text.length > 32_768) return Failure.Invalid
            val link = text.trim()
            if (link.startsWith("nola-worker-relay:", ignoreCase = true)) return Failure.Worker
            return runCatching {
                val uri = URI(link)
                require(!uri.host.isNullOrBlank() && uri.userInfo == null && uri.rawQuery == null)
                require(uri.scheme.equals("https", true) || (uri.scheme.equals("http", true) &&
                    uri.host.lowercase() in setOf("localhost", "127.0.0.1", "[::1]")))
                val parameters = mutableMapOf<String, String>()
                for (pair in requireNotNull(uri.rawFragment).split('&')) {
                    val key = pair.substringBefore('=')
                    val value = pair.substringAfter('=', "")
                    if (key == "wt") return Failure.Worker
                    require(key in keys && value.isNotEmpty() && parameters.put(key, value) == null)
                }
                val room = parameters.getValue("r")
                require(parameters["v"] == "1" && roomPattern.matches(room))
                for (key in listOf("pk", "psk")) {
                    val value = parameters.getValue(key)
                    require(value.length == 43 && base64Url.matches(value))
                }
                parameters["relays"]?.let { require(base64Url.matches(it)) }
                parameters["probe_ms"]?.let { require(it.toULongOrNull() != null) }
                val ticket = parameters.getValue("ct")
                val payload = ticket.substringBefore('.')
                val signature = ticket.substringAfter('.', "")
                require(signature.length == 86 && base64Url.matches(signature) && base64Url.matches(payload))
                val body = Json.parseToJsonElement(Base64.getUrlDecoder().decode(payload).decodeToString()).jsonObject
                require(body["v"] == JsonPrimitive(1) && body["room_id"] == JsonPrimitive(room))
                if (body["role"] == JsonPrimitive("worker")) return Failure.Worker
                require(body["role"] == JsonPrimitive("mobile"))
                val device = body.getValue("device_id").jsonPrimitive.content
                require(mobileDevice.matches(device))
                if (body.getValue("exp").jsonPrimitive.long <= System.currentTimeMillis() / 1000) return Failure.Expired
                Ready(link, room, device.takeLast(6).uppercase())
            }.getOrDefault(Failure.Invalid)
        }
    }
}

internal fun relayLogicalOrigin(roomId: String): String =
    "http://relay-${roomId.trim().lowercase()}.localhost"

internal fun isRelayLogicalOrigin(raw: String): Boolean = runCatching {
    val host = URI(normalizeWebHostBaseUrl(raw)).host?.lowercase().orEmpty()
    host.startsWith("relay-") && host.endsWith(".localhost")
}.getOrDefault(false)

internal fun sameWebHostOrigin(first: String, second: String): Boolean = runCatching {
    val a = URI(normalizeWebHostBaseUrl(first))
    val b = URI(normalizeWebHostBaseUrl(second))
    fun port(uri: URI) = if (uri.port >= 0) uri.port else if (uri.scheme.equals("https", true)) 443 else 80
    a.host != null && b.host != null && a.scheme.equals(b.scheme, true) && a.host.equals(b.host, true) && port(a) == port(b)
}.getOrDefault(false)

/** Saved credentials are reusable only for the same normalized endpoint. */
internal fun sameWebHostDestination(first: String, second: String): Boolean = runCatching {
    val a = URI(normalizeWebHostBaseUrl(first))
    val b = URI(normalizeWebHostBaseUrl(second))
    sameWebHostOrigin(first, second) && a.path.orEmpty().trimEnd('/') == b.path.orEmpty().trimEnd('/')
}.getOrDefault(false)

internal fun webHostConnectionToken(currentUrl: String, savedToken: String, destination: String, enteredToken: String): String =
    enteredToken.trim().ifEmpty { if (sameWebHostDestination(currentUrl, destination)) savedToken else "" }

internal data class WebHostConnectionSetup(val origin: String, val hostId: String, val token: String) {
    companion object {
        fun decode(text: String): WebHostConnectionSetup? = runCatching {
            require(text.length <= 32_768)
            val value = Json.parseToJsonElement(text).jsonObject
            fun string(name: String): String {
                val item = value.getValue(name).jsonPrimitive
                require(item.isString)
                return item.content.trim()
            }
            require(string("type") in setOf("nola.server.connection", "server.started"))
            val version = value.getValue("protocol_version").jsonPrimitive
            require(!version.isString && version.intOrNull == 1)
            val origin = string("origin")
            val uri = URI(origin)
            require(uri.scheme?.lowercase() in setOf("http", "https") && isAllowedWebHostTransport(origin))
            require(uri.userInfo == null && uri.query == null && uri.fragment == null && uri.path.orEmpty() in setOf("", "/"))
            val id = string("host_id")
            val token = string("access_token")
            require(id.isNotEmpty() && token.isNotEmpty())
            WebHostConnectionSetup(origin, id, token)
        }.getOrNull()
    }
}

internal enum class WebHostVerificationFailure {
    UnsupportedProtocol,
    IdentityChanged
}

internal class WebHostVerificationException(
    val failure: WebHostVerificationFailure
) : IllegalStateException()

internal suspend fun verifyWebHostConnection(
    expectedHostIdentity: String,
    importedHostIdentity: String? = null,
    fetchSettings: suspend () -> AgentSettingsResponse
): String {
    val identity = fetchSettings().hostIdentity
    if (
        identity == null ||
        identity.id.length !in 16..128 || identity.id.any { !it.isLetterOrDigit() && it != '-' && it != '_' } ||
        identity.permissionProtocolVersion != HOST_PERMISSION_PROTOCOL_VERSION
    ) {
        throw WebHostVerificationException(WebHostVerificationFailure.UnsupportedProtocol)
    }
    if ((expectedHostIdentity.isNotBlank() && expectedHostIdentity != identity.id) ||
        (importedHostIdentity != null && importedHostIdentity != identity.id)) {
        throw WebHostVerificationException(WebHostVerificationFailure.IdentityChanged)
    }
    return identity.id
}

internal fun tailcatErrorStringRes(code: String): Int = when {
    code == "native_host_dns" -> R.string.models_tailcat_error_dns
    code == "native_host_timeout" -> R.string.models_tailcat_error_timeout
    code == "native_host_certificate" -> R.string.models_tailcat_error_certificate
    code == "native_host_permission" -> R.string.models_tailcat_error_permission
    code == "transport_suspended" -> R.string.models_tailcat_error_suspended
    code == "transport_host_identity_mismatch" -> R.string.models_tailcat_error_identity_mismatch
    code == "transport_capacity_reached" -> R.string.models_tailcat_error_capacity
    code == "tailcat_not_available" -> R.string.models_tailcat_error_not_available
    code == "tailcat_start_timeout" -> R.string.models_tailcat_error_start_timeout
    code.startsWith("grant:") -> R.string.models_tailcat_error_grant
    else -> R.string.models_tailcat_verify_failed
}

internal fun webHostConnectionMessage(context: Context, error: Throwable, verifyingPairedHost: Boolean = false): String =
    resolveWebHostConnectionMessage(
        error = error,
        verifyingPairedHost = verifyingPairedHost,
        resolveString = { resId -> context.getString(resId) },
        resolveFormattedString = { resId, arg -> context.getString(resId, arg) },
    )

internal fun resolveWebHostConnectionMessage(
    error: Throwable,
    verifyingPairedHost: Boolean = false,
    resolveString: (Int) -> String,
    resolveFormattedString: (Int, Any) -> String = { resId, arg -> "${resolveString(resId)}:$arg" },
): String {
    val raw = error.message.orEmpty()
    val normalized = raw.lowercase()
    if (error is com.nola.data.remote.api.TailcatConnectionException) {
        return resolveString(tailcatErrorStringRes(error.code))
    }
    if (verifyingPairedHost && error is com.nola.data.remote.api.WebHostStatusException &&
        error.verificationRoute == com.nola.data.remote.dto.VerifiedHostTransport.DirectWithoutTailcat
    ) {
        return resolveFormattedString(R.string.models_direct_verify_failed_without_tailcat, error.statusCode)
    }
    if (error is WebHostVerificationException) {
        return when (error.failure) {
            WebHostVerificationFailure.UnsupportedProtocol -> resolveString(R.string.models_error_host_protocol)
            WebHostVerificationFailure.IdentityChanged -> resolveString(R.string.models_error_host_identity_changed)
        }
    }
    if (raw == resolveString(R.string.models_error_host_pairing_failed)) {
        return raw
    }
    val canonical = (error as? com.nola.data.remote.api.WebHostStatusException)?.canonicalError
    if (canonical != null) {
        when (canonical.category) {
            ErrorCategory.AUTH -> return resolveString(R.string.models_error_host_unauthorized)
            ErrorCategory.NETWORK -> {
                val resId = if (canonical.code.contains("timeout", ignoreCase = true)) {
                    R.string.models_error_host_timeout
                } else {
                    R.string.models_error_host_unreachable
                }
                return resolveString(resId)
            }
            ErrorCategory.RATE_LIMIT,
            ErrorCategory.UPSTREAM,
            ErrorCategory.CONFLICT -> {
                return canonical.userMessage.takeIf { it.isNotBlank() }
                    ?: resolveString(R.string.models_error_host_generic)
            }
            else -> Unit
        }
    }
    return when {
        error is java.net.SocketTimeoutException || normalized.contains("timed out") ->
            resolveString(R.string.models_error_host_timeout)
        error is java.net.ConnectException ||
            error is java.net.UnknownHostException ||
            normalized.contains("failed to connect") ||
            normalized.contains("connection refused") ->
            resolveString(R.string.models_error_host_unreachable)
        error is com.nola.data.remote.api.WebHostStatusException && (error.statusCode == 401 || error.statusCode == 403) ->
            resolveString(R.string.models_error_host_unauthorized)
        normalized.contains("401") || normalized.contains("403") || normalized.contains("unauthorized") ->
            resolveString(R.string.models_error_host_unauthorized)
        else -> resolveString(R.string.models_error_host_generic)
    }
}

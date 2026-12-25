package com.nola.ui.screen.models

import android.content.Context
import com.nola.R
import com.nola.core.ErrorCategory
import com.nola.data.remote.dto.AgentSettingsResponse
import com.nola.data.remote.dto.HOST_PERMISSION_PROTOCOL_VERSION
import com.nola.data.remote.api.normalizeWebHostBaseUrl
import com.nola.data.remote.api.isAllowedWebHostTransport
import java.net.URI
import kotlinx.serialization.json.*

internal fun isRelayPairingUrl(raw: String): Boolean {
    val trimmed = raw.trim()
    val hashIdx = trimmed.indexOf('#')
    if (hashIdx < 0) return false
    val frag = trimmed.substring(hashIdx + 1)
    return frag.contains("v=1") && frag.contains("r=") && frag.contains("ct=") && frag.contains("psk=")
}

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

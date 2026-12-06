package com.nola.domain.model

import com.nola.core.AgentCoreNative
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.jsonPrimitive
import java.net.URI

/** Shared admission rule for remote model endpoints backed by Rust Core. */
object RemoteModelEndpointURL {
    fun isValid(value: String): Boolean {
        val coreResult = runCatching {
            AgentCoreNative.nativeValidateRemoteEndpointUrl(value.toByteArray(Charsets.UTF_8))
                ?.toString(Charsets.UTF_8)
                ?.let { Json.parseToJsonElement(it) as? JsonObject }
                ?.get("valid")?.jsonPrimitive?.booleanOrNull
        }.getOrNull()
        if (coreResult != null) return coreResult
        return runCatching {
            val uri = URI(value.trim())
            (uri.scheme.equals("http", ignoreCase = true) || uri.scheme.equals("https", ignoreCase = true)) &&
                !uri.host.isNullOrEmpty() && uri.rawUserInfo == null && uri.rawFragment == null
        }.getOrDefault(false)
    }
}

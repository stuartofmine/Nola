package com.nola.core

import com.nola.domain.model.ModelInfo
import com.nola.domain.model.ModelParameters
import com.nola.domain.model.ModelWireProtocol
import com.nola.llm.provider.OpenAiProvider
import java.net.URI
import java.security.MessageDigest
import kotlinx.serialization.json.*

internal fun invocationSha256(value: String): String = MessageDigest.getInstance("SHA-256")
    .digest(value.toByteArray(Charsets.UTF_8)).joinToString("") { "%02x".format(it.toInt() and 255) }

internal fun canonicalInvocationJson(value: JsonElement): JsonElement = when (value) {
    is JsonObject -> JsonObject(value.toSortedMap().mapValues { canonicalInvocationJson(it.value) })
    is JsonArray -> JsonArray(value.map(::canonicalInvocationJson))
    else -> value
}

internal fun androidHttpModelRoute(config: OpenAiProvider.Config): JsonObject {
    val uri = URI(config.baseUrl)
    val scheme = uri.scheme?.lowercase()
    require(scheme in listOf("http", "https") && !uri.host.isNullOrBlank() &&
        uri.rawUserInfo == null && uri.rawFragment == null) { "Invalid model route" }
    val port = uri.port.takeUnless { it == -1 || scheme == "https" && it == 443 || scheme == "http" && it == 80 }
    val host = uri.host.lowercase().let { if (':' in it && !it.startsWith("[")) "[$it]" else it }
    val endpoint = "$scheme://$host${port?.let { ":$it" }.orEmpty()}${uri.rawPath.takeUnless { it.isNullOrEmpty() } ?: "/"}"
    fun source(present: Boolean) = buildJsonObject { put("kind", if (present) "ephemeral" else "none") }
    val plan = config.chatGptPlan
    if (plan != null) require(config.apiKey.isEmpty() && config.model == "${plan.account}/${plan.model}")
    return buildJsonObject {
        put("kind", "http"); put("protocol", plan?.protocol ?: config.wireProtocol.wireValue)
        val limit = when (config.wireProtocol) {
            ModelWireProtocol.Responses -> "max_output_tokens"
            ModelWireProtocol.ChatCompletions -> config.executionCapabilities.chatOutputTokenField.explicitKey
            else -> "max_tokens"
        }
        limit?.let { put("output_token_field", it) }
        put("provider", if (plan == null) JsonNull else JsonPrimitive("ChatGPT"))
        put("endpoint", endpoint); put("model", plan?.model ?: config.model)
        put("siwc_account", JsonNull)
        put("endpoint_query_sha256", uri.rawQuery?.let { JsonPrimitive(invocationSha256(it)) } ?: JsonNull)
        put("endpoint_query_source", source(uri.rawQuery != null))
        put("credential_sha256", invocationSha256(config.apiKey))
        put("credential_source", if (plan == null) source(config.apiKey.isNotEmpty()) else buildJsonObject {
            put("kind", "account"); put("account_id", plan.account)
        })
    }
}

internal fun androidNativeModelRoute(modelId: String): JsonObject = buildJsonObject {
    put("kind", "native"); put("adapter", "llama_cpp"); put("adapter_contract_revision", 1)
    put("model_id", modelId); put("profile_ref", JsonNull)
}

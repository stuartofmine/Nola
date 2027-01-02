package com.nola.data.repository

import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.extractJsonArray
import com.nola.domain.model.ModelWireProtocol
import com.nola.domain.model.RemoteModelEndpointURL
import kotlinx.serialization.json.*

internal data class ModelProviderPreset(
    val id: String,
    val title: String,
    val endpoint: String,
    val protocol: ModelWireProtocol,
    val requiresKey: Boolean,
    val suggestedModels: List<String>,
)

data class ModelAccountSummary(val id: String, val name: String, val source: String, val state: String)
data class ModelConnectionSummary(val id: String, val name: String, val address: String,
    val accountId: String?, val source: String, val enabled: Boolean, val models: List<String>)
data class ModelConnectionInventory(val connections: List<ModelConnectionSummary>, val accounts: List<ModelAccountSummary>)

/** Only public Core projections cross this boundary. Credential references are not UI fields. */
class ModelConnectionRepository(private val runtime: AndroidApplicationRuntime) {
    internal fun providerPresets(): List<ModelProviderPreset> {
        val presets = runtime.query("model_provider_presets").extractJsonArray("presets").map { row ->
            val item = row.jsonObject
            val id = item.getValue("id").jsonPrimitive.content
            val address = item.getValue("endpoint").jsonPrimitive.content
            require(id.isNotBlank() && if (id == "custom") address.isEmpty() else RemoteModelEndpointURL.isValid(address))
            ModelProviderPreset(
                id = id,
                title = item.getValue("title").jsonPrimitive.content,
                endpoint = address,
                protocol = requireNotNull(ModelWireProtocol.fromWireValue(item.getValue("wire").jsonPrimitive.content)),
                requiresKey = item.getValue("requires_api_key").jsonPrimitive.boolean,
                suggestedModels = item.getValue("suggested_models").jsonArray.map { it.jsonPrimitive.content }.distinct(),
            )
        }
        require(presets.any { it.id == "custom" } && presets.distinctBy { it.id }.size == presets.size)
        return presets
    }

    /** Turn a model on or off. Core answers with what a person should hear about and how to take it back. */
    fun switch(command: JsonObject): JsonObject = runtime.execute(buildJsonObject { put("type", "model"); put("command", command) }).jsonObject

    fun load(): ModelConnectionInventory {
        fun read(type: String, vararg keys: String) = runtime.execute(buildJsonObject {
            put("type", "model"); put("command", buildJsonObject { put("type", type) })
        }).extractJsonArray(*keys)
        val connections = read("list_connections", "connections", "items", "records").map { snapshot ->
            val document = snapshot.jsonObject.getValue("document").jsonObject
            require(document.getValue("format_version").jsonPrimitive.int == 1) { "Unsupported model connection format" }
            val value = document.getValue("connection").jsonObject
            ModelConnectionSummary(value.getValue("id").jsonPrimitive.content,
                value.getValue("display_name").jsonPrimitive.content, value.getValue("base_url").jsonPrimitive.content,
                value["account_id"]?.jsonPrimitive?.contentOrNull, value.getValue("source").jsonPrimitive.content,
                value.getValue("enabled").jsonPrimitive.boolean,
                (document["catalog"] as? JsonObject)?.get("models")?.jsonArray.orEmpty().map {
                    it.jsonObject.getValue("display_name").jsonPrimitive.content
                })
        }
        val accounts = read("list_accounts", "accounts", "items", "records").map { snapshot ->
            val value = snapshot.jsonObject.getValue("account").jsonObject
            ModelAccountSummary(value.getValue("id").jsonPrimitive.content, value.getValue("display_name").jsonPrimitive.content,
                value.getValue("source").jsonPrimitive.content, value.getValue("state").jsonPrimitive.content)
        }
        return ModelConnectionInventory(connections, accounts)
    }
}

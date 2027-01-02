// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.llm

import com.nola.core.AgentCoreNative
import com.nola.core.NolaJson
import com.nola.core.arr
import com.nola.core.nonBlankExactStr
import com.nola.core.str
import com.nola.data.local.ApiModelCatalog
import com.nola.domain.model.ModelWireProtocol
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/** The models that an address offers, before anything of it is saved. */
internal fun discoverRemoteModelsViaCore(
    endpoint: String,
    apiKey: String,
    wireProtocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions,
): ApiModelCatalog {
    val req = buildJsonObject {
        put("endpoint", endpoint.trim())
        put("wire_protocol", wireProtocol.wireValue)
        put("api_key", apiKey)
    }.toString().toByteArray(Charsets.UTF_8)
    val raw = AgentCoreNative.nativeModelCatalogDiscover(req)
        ?: throw IllegalStateException("Core model catalog discovery returned null")
    val obj = NolaJson.Lenient.decodeFromString<JsonObject>(raw.toString(Charsets.UTF_8))
    if (obj["ok"]?.jsonPrimitive?.content != "true") {
        val err = obj["error"]?.jsonPrimitive?.content?.takeIf { it.isNotBlank() } ?: "Model discovery failed"
        throw IllegalStateException(err)
    }
    val models = linkedMapOf<String, JsonObject>()
    for (item in obj.arr("models").orEmpty()) {
        val row = item as? JsonObject ?: continue
        val id = row.nonBlankExactStr("model_id") ?: continue
        if (ModelWireProtocol.fromWireValue(row.str("protocol").orEmpty()) == wireProtocol) {
            models.putIfAbsent(id, row)
        }
    }
    return ApiModelCatalog(endpoint.trim().trimEnd('/'), wireProtocol, models)
}

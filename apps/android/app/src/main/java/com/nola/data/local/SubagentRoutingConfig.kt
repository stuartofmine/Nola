// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.local

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull

const val PRODUCT_SETTING_SUBAGENT_ROUTING = "chat.subagent_routing"

data class SubagentRoutingConfig(
    val defaultSubagentModel: String? = null,
    val fastModel: String? = null,
    val strongModel: String? = null,
) {
    val hasAnyConfigured: Boolean
        get() = !defaultSubagentModel.isNullOrBlank() ||
            !fastModel.isNullOrBlank() ||
            !strongModel.isNullOrBlank()

    val configuredCount: Int
        get() = listOf(defaultSubagentModel, fastModel, strongModel).count { !it.isNullOrBlank() }

    fun normalized(): SubagentRoutingConfig = SubagentRoutingConfig(
        defaultSubagentModel = defaultSubagentModel?.trim()?.takeIf { it.isNotEmpty() },
        fastModel = fastModel?.trim()?.takeIf { it.isNotEmpty() },
        strongModel = strongModel?.trim()?.takeIf { it.isNotEmpty() },
    )

    fun toJsonObject(): JsonObject {
        val clean = normalized()
        return buildJsonObject {
            put("default_subagent_model", clean.defaultSubagentModel?.let(::JsonPrimitive) ?: JsonNull)
            put("fast_model", clean.fastModel?.let(::JsonPrimitive) ?: JsonNull)
            put("strong_model", clean.strongModel?.let(::JsonPrimitive) ?: JsonNull)
        }
    }

    fun toValueJson(): String = toJsonObject().toString()

    // Both Core and a paired Host merge only supplied keys. Keep explicit null
    // when the user returns a slot to the chat model.
    internal fun changesFrom(previous: SubagentRoutingConfig): JsonObject {
        val before = previous.toJsonObject()
        return JsonObject(toJsonObject().filter { (key, value) -> before[key] != value })
    }

    companion object {
        fun fromJsonObject(obj: JsonObject?): SubagentRoutingConfig {
            if (obj == null) return SubagentRoutingConfig()
            fun pick(vararg keys: String): String? =
                keys.firstNotNullOfOrNull { key ->
                    (obj[key] as? JsonPrimitive)
                        ?.takeIf { it.isString }
                        ?.contentOrNull
                        ?.trim()
                        ?.takeIf { it.isNotEmpty() }
                }
            return SubagentRoutingConfig(
                defaultSubagentModel = pick("default_subagent_model", "defaultSubagentModel"),
                fastModel = pick("fast_model", "fastModel"),
                strongModel = pick("strong_model", "strongModel"),
            )
        }

        fun fromValueJson(valueJson: String?): SubagentRoutingConfig {
            if (valueJson.isNullOrBlank()) return SubagentRoutingConfig()
            val element = runCatching { Json.parseToJsonElement(valueJson) }.getOrNull() ?: return SubagentRoutingConfig()
            return fromJsonObject(element as? JsonObject)
        }
    }
}

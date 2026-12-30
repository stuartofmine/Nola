// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.local

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull

const val PRODUCT_SETTING_SUBAGENT_ROUTING = "chat.subagent_routing"
const val PRODUCT_SETTING_DEFAULT_IMAGE_MODEL = "chat.default_image_model"
const val PRODUCT_SETTING_DEFAULT_VIDEO_MODEL = "chat.default_video_model"

/** The models that can make pictures, or videos. Core decides which. The first option stands for no choice. */
data class MediaModelChoices(val selected: String, val options: List<Pair<String, String>>)

data class SubagentRoutingConfig(
    val defaultSubagentModel: String? = null,
    val fastModel: String? = null,
    val strongModel: String? = null,
    val defaultImageModel: String? = null,
    val defaultVideoModel: String? = null,
    val mediaModels: Map<String, MediaModelChoices> = emptyMap(),
) {
    val hasAnyConfigured: Boolean
        get() = !defaultSubagentModel.isNullOrBlank() ||
            !fastModel.isNullOrBlank() ||
            !strongModel.isNullOrBlank() ||
            !defaultImageModel.isNullOrBlank() ||
            !defaultVideoModel.isNullOrBlank()

    val configuredCount: Int
        get() = listOf(defaultSubagentModel, fastModel, strongModel, defaultImageModel, defaultVideoModel)
            .count { !it.isNullOrBlank() }

    fun normalized(): SubagentRoutingConfig = SubagentRoutingConfig(
        defaultSubagentModel = defaultSubagentModel?.trim()?.takeIf { it.isNotEmpty() },
        fastModel = fastModel?.trim()?.takeIf { it.isNotEmpty() },
        strongModel = strongModel?.trim()?.takeIf { it.isNotEmpty() },
        defaultImageModel = defaultImageModel?.trim()?.takeIf { it.isNotEmpty() },
        defaultVideoModel = defaultVideoModel?.trim()?.takeIf { it.isNotEmpty() },
        mediaModels = mediaModels,
    )

    /** Core names the saved models the way it lists them. */
    fun withMediaModels(answer: JsonObject?): SubagentRoutingConfig {
        fun text(value: Any?) = (value as? JsonPrimitive)?.contentOrNull.orEmpty()
        val choices = answer.orEmpty().mapNotNull { (kind, value) ->
            val offer = value as? JsonObject ?: return@mapNotNull null
            kind to MediaModelChoices(text(offer["selected"]), (offer["options"] as? JsonArray).orEmpty()
                .mapNotNull { option -> (option as? JsonObject)?.let { text(it["value"]) to text(it["label"]) } })
        }.toMap()
        return copy(
            defaultImageModel = choices["image"]?.selected ?: defaultImageModel,
            defaultVideoModel = choices["video"]?.selected ?: defaultVideoModel,
            mediaModels = choices,
        ).normalized()
    }

    fun toJsonObject(): JsonObject {
        val clean = normalized()
        return buildJsonObject {
            put("default_subagent_model", clean.defaultSubagentModel?.let(::JsonPrimitive) ?: JsonNull)
            put("fast_model", clean.fastModel?.let(::JsonPrimitive) ?: JsonNull)
            put("strong_model", clean.strongModel?.let(::JsonPrimitive) ?: JsonNull)
        }
    }

    fun toHostPatchJsonObject(): JsonObject {
        val clean = normalized()
        return buildJsonObject {
            put("default_subagent_model", clean.defaultSubagentModel?.let(::JsonPrimitive) ?: JsonNull)
            put("fast_model", clean.fastModel?.let(::JsonPrimitive) ?: JsonNull)
            put("strong_model", clean.strongModel?.let(::JsonPrimitive) ?: JsonNull)
            put("default_image_model", clean.defaultImageModel?.let(::JsonPrimitive) ?: JsonNull)
            put("default_video_model", clean.defaultVideoModel?.let(::JsonPrimitive) ?: JsonNull)
        }
    }

    fun toValueJson(): String = toJsonObject().toString()

    // Both Core and a paired Host merge only supplied keys. Keep explicit null
    // when the user returns a slot to the chat model.
    internal fun changesFrom(previous: SubagentRoutingConfig): JsonObject {
        val before = previous.toJsonObject()
        return JsonObject(toJsonObject().filter { (key, value) -> before[key] != value })
    }

    internal fun hostChangesFrom(previous: SubagentRoutingConfig): JsonObject {
        val before = previous.toHostPatchJsonObject()
        return JsonObject(toHostPatchJsonObject().filter { (key, value) -> before[key] != value })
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
                defaultImageModel = pick("default_image_model", "defaultImageModel"),
                defaultVideoModel = pick("default_video_model", "defaultVideoModel"),
            )
        }

        fun fromValueJson(valueJson: String?): SubagentRoutingConfig {
            if (valueJson.isNullOrBlank()) return SubagentRoutingConfig()
            val element = runCatching { Json.parseToJsonElement(valueJson) }.getOrNull() ?: return SubagentRoutingConfig()
            return fromJsonObject(element as? JsonObject)
        }

        fun singleSlotJson(fieldKey: String, value: String?): String = buildJsonObject {
            put(fieldKey, value?.trim()?.takeIf { it.isNotEmpty() }?.let(::JsonPrimitive) ?: JsonNull)
        }.toString()
    }
}

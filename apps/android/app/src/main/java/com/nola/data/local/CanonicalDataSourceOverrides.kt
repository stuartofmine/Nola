package com.nola.data.local

import com.nola.core.NolaJson
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

@Serializable
internal enum class CanonicalDataSourceOverride {
    @SerialName("inherit") Inherit,
    @SerialName("enabled") Enabled,
    @SerialName("disabled") Disabled
}

internal class CanonicalDataSourceOverrides(
    private val execute: (JsonElement) -> JsonElement
) {
    private val projectionJson = NolaJson.Default

    /** Without a [model], Core takes the one of the conversation. */
    fun resolve(conversationId: String, model: String? = null): List<CanonicalDataSourceSelection> {
        require(conversationId.isNotBlank())
        return selections(conversationId, model)
    }

    /** What a new conversation starts with, whichever model reads: see [CanonicalDataSourceSelection.localOnly]. */
    fun resolveDefaults(): List<CanonicalDataSourceSelection> = selections(null, null)

    private fun selections(conversationId: String?, model: String?): List<CanonicalDataSourceSelection> {
        val result = execute(buildJsonObject {
            put("type", "data_source")
            put("command", buildJsonObject {
                put("type", "resolve_for_conversation")
                if (conversationId != null) put("conversation_id", conversationId) else put("any_model", true)
                if (model != null) put("model", model)
            })
        })
        return projectionJson.decodeFromJsonElement(ListSerializer(CanonicalDataSourceSelection.serializer()), result)
    }
    fun get(conversationId: String, sourceId: String): CanonicalDataSourceOverride =
        NolaJson.Default.decodeFromJsonElement(CanonicalDataSourceOverride.serializer(), command(
            "get_conversation_override", conversationId, sourceId
        ))

    fun set(
        conversationId: String,
        sourceId: String,
        value: CanonicalDataSourceOverride,
        updatedAtMs: Long,
        model: String?
    ) {
        check(command("set_conversation_override", conversationId, sourceId, value, updatedAtMs, model)
            == JsonPrimitive(true)) { "Application did not acknowledge the data-source override" }
    }

    private fun command(
        type: String,
        conversationId: String,
        sourceId: String,
        value: CanonicalDataSourceOverride? = null,
        updatedAtMs: Long? = null,
        model: String? = null
    ): JsonElement {
        require(conversationId.isNotBlank() && sourceId.isNotBlank())
        return execute(buildJsonObject {
            put("type", "data_source")
            put("command", buildJsonObject {
                put("type", type)
                put("conversation_id", conversationId)
                put("source_id", sourceId)
                if (model != null) put("model", model)
                if (value != null) put("value", Json.encodeToJsonElement(CanonicalDataSourceOverride.serializer(), value))
                if (updatedAtMs != null) put("updated_at_ms", updatedAtMs)
            })
        })
    }
}

@Serializable
internal data class CanonicalDataSourceSelection(
    @SerialName("source_id") val sourceId: String,
    @SerialName("source_revision") val sourceRevision: Long,
    val enabled: Boolean,
    val usable: Boolean,
    @SerialName("should_refresh") val shouldRefresh: Boolean,
    val reason: String,
    @SerialName("can_select") val canSelect: Boolean = false,
    @SerialName("local_override") val localOverride: CanonicalDataSourceOverride? = null,
    @SerialName("local_only") val localOnly: Boolean = false,
    @SerialName("policy_reason") val policyReason: String? = null,
    @SerialName("content_reference") val contentReference: CanonicalSourceContentReference?,
    @SerialName("observed_at_ms") val observedAtMs: Long?,
    @SerialName("schema_version") val schemaVersion: Int?
)

@Serializable
internal data class CanonicalSourceContentReference(
    val uri: String,
    @SerialName("mime_type") val mimeType: String,
    @SerialName("byte_count") val byteCount: Long,
    @SerialName("content_version") val contentVersion: String
)

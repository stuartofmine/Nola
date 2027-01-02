package com.nola.domain.projection

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Read-only display facts shared by public projections and rich Core Parts. Not grants or read handles. */
enum class TextReviewState { Pending, Approved, Rejected, Interrupted }

data class CapabilityOrigin(
    val kind: String = "unknown",
    val providerId: String? = null,
    val providerTitle: String? = null,
    val namespace: String? = null,
)

data class ToolPermissionDisplay(
    val requestId: String,
    val permissionDomain: String,
    val rationale: String,
    val decision: String? = null,
)

data class PartArtifact(val uri: String, val name: String, val mimeType: String? = null, val operation: String? = null)

object PublicPartSemanticsDecoder {
    fun review(value: JsonElement?): TextReviewState? = value.present()?.let {
        when (it.string("review")) {
            "pending" -> TextReviewState.Pending
            "approved" -> TextReviewState.Approved
            "rejected" -> TextReviewState.Rejected
            "interrupted" -> TextReviewState.Interrupted
            else -> error("Unknown text review")
        }
    }

    fun origin(value: JsonElement): CapabilityOrigin {
        val obj = value.named("origin")
        val kind = if ("kind" in obj) obj.string("kind") else "unknown"
        require(kind in setOf("unknown", "builtin", "core", "skill", "mcp", "device", "extension", "internal"))
        return CapabilityOrigin(kind, obj.optionalString("provider_id"), obj.optionalString("provider_title"), obj.optionalString("namespace"))
    }

    fun permission(value: JsonElement?): ToolPermissionDisplay? = value.present()?.let {
        val obj = it.named("permission")
        ToolPermissionDisplay(obj.string("request_id"), obj.string("permission_domain"), obj.string("rationale"), obj.optionalString("decision"))
    }

    fun artifact(value: JsonElement): PartArtifact {
        val obj = value.named("artifact")
        return PartArtifact(obj.string("uri"), obj.string("name"), obj.optionalString("mime_type"), obj.optionalString("operation"))
    }

    fun unsigned(value: JsonElement?): ULong? = value.present()?.let {
        val primitive = it as? JsonPrimitive ?: error("Expected unsigned integer")
        require(!primitive.isString) { "Unsigned integer cannot be a string" }
        require(primitive.content.isNotEmpty() && primitive.content.all { digit -> digit in '0'..'9' } &&
            (primitive.content.length == 1 || primitive.content.first() != '0')) { "Invalid unsigned integer syntax" }
        primitive.content.toULongOrNull() ?: error("Unsigned integer out of range")
    }
}

private fun JsonElement?.present(): JsonElement? = this?.takeUnless { it is JsonNull }
private fun JsonElement.string(label: String): String = (this as? JsonPrimitive)?.takeIf { it.isString }?.content
    ?: error("$label must be a string")
private fun JsonObject.string(key: String): String = getValue(key).string(key)
private fun JsonObject.optionalString(key: String): String? = this[key].present()?.string(key)
private fun JsonElement.named(label: String): JsonObject = this as? JsonObject ?: error("$label must be an object")

package com.nola.core

import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull

@OptIn(ExperimentalSerializationApi::class)
object NolaJson {
    /** Canonical lenient wire/default codec: ignores unknown keys, encodes defaults, coerces inputs. */
    val Default: Json = Json {
        ignoreUnknownKeys = true
        isLenient = true
        encodeDefaults = true
        coerceInputValues = true
    }

    /** Canonical strict codec rejecting unknown keys for local schema validation. */
    val Strict: Json = Json {
        ignoreUnknownKeys = false
        explicitNulls = false
        encodeDefaults = true
        prettyPrint = false
    }

    /** Canonical pretty-printed codec for human-readable dumps and diagnostics. */
    val Pretty: Json = Json {
        prettyPrint = true
        encodeDefaults = true
    }

    // Backwards-compatible aliases to the 3 canonical instances.
    val Lenient: Json get() = Default
    val LenientHttp: Json get() = Default
    val Wire: Json get() = Default
    val WireNoNulls: Json get() = Default
    val WireCoerced: Json get() = Default
    val WireWithNulls: Json get() = Default
    val StrictNoNulls: Json get() = Strict
    val PrettyDefaults: Json get() = Pretty
}

fun JsonObject.str(key: String): String? = (this[key] as? JsonPrimitive)?.contentOrNull

fun JsonObject.nonBlankStr(key: String): String? = str(key)?.takeIf { it.isNotBlank() }

fun JsonObject.exactStr(key: String): String? =
    (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content

fun JsonObject.nonBlankExactStr(key: String): String? = exactStr(key)?.takeIf { it.isNotBlank() }

fun JsonObject.bool(key: String): Boolean? = (this[key] as? JsonPrimitive)?.booleanOrNull

fun JsonObject.int(key: String): Int? = (this[key] as? JsonPrimitive)?.intOrNull

fun JsonObject.long(key: String): Long? = (this[key] as? JsonPrimitive)?.longOrNull

fun JsonObject.double(key: String): Double? = (this[key] as? JsonPrimitive)?.doubleOrNull

fun JsonObject.obj(key: String): JsonObject? = this[key] as? JsonObject

fun JsonObject.arr(key: String): JsonArray? = this[key] as? JsonArray

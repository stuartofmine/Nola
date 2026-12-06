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
    /** Standard decoder/encoder ignoring unknown keys with default null handling. */
    val Default: Json = Json {
        ignoreUnknownKeys = true
    }

    /** Lenient reader/writer ignoring unknown keys and omitting explicit nulls. */
    val Lenient: Json = Json {
        ignoreUnknownKeys = true
        isLenient = true
        explicitNulls = false
    }

    /** Lenient HTTP client codec ignoring unknown keys. */
    val LenientHttp: Json = Json {
        ignoreUnknownKeys = true
        isLenient = true
        prettyPrint = false
    }

    /** Wire codec ignoring unknown keys and encoding default values. */
    val Wire: Json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    /** Wire codec ignoring unknown keys, encoding defaults, and omitting explicit nulls. */
    val WireNoNulls: Json = Json {
        ignoreUnknownKeys = true
        explicitNulls = false
        encodeDefaults = true
    }

    /** Wire codec with lenient parsing and coerced defaults. */
    val WireCoerced: Json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
        isLenient = true
        coerceInputValues = true
    }

    /** Wire codec preserving explicit nulls for UI/state patches. */
    val WireWithNulls: Json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
        explicitNulls = true
    }

    /** Strict codec rejecting unknown keys for local schema validation. */
    val Strict: Json = Json {
        ignoreUnknownKeys = false
        prettyPrint = false
    }

    /** Strict codec encoding defaults and omitting explicit nulls. */
    val StrictNoNulls: Json = Json {
        ignoreUnknownKeys = false
        explicitNulls = false
        encodeDefaults = true
    }

    /** Pretty-printed JSON without defaults. */
    val Pretty: Json = Json {
        prettyPrint = true
    }

    /** Pretty-printed JSON with defaults included. */
    val PrettyDefaults: Json = Json {
        prettyPrint = true
        encodeDefaults = true
    }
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

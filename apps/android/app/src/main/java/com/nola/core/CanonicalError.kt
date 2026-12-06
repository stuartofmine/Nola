// SPDX-License-Identifier: Apache-2.0
package com.nola.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

/** Schema version for [CanonicalError] wire payloads. */
const val CANONICAL_ERROR_SCHEMA_VERSION: Int = 1

/** High-level semantic category for a [CanonicalError], matching `nola_types::ErrorCategory`. */
enum class ErrorCategory(val wireValue: String) {
    VALIDATION("validation"),
    AUTH("auth"),
    NOT_FOUND("not_found"),
    CONFLICT("conflict"),
    RATE_LIMIT("rate_limit"),
    UPSTREAM("upstream"),
    NETWORK("network"),
    CANCELLED("cancelled"),
    STORAGE("storage"),
    INTERNAL("internal");

    fun defaultRetryable(): Boolean = when (this) {
        RATE_LIMIT, UPSTREAM, NETWORK -> true
        VALIDATION, AUTH, NOT_FOUND, CONFLICT, CANCELLED, STORAGE, INTERNAL -> false
    }

    fun defaultRecoveryAction(): RecoveryAction = when (this) {
        VALIDATION -> RecoveryAction.EDIT_AND_RETRY
        AUTH -> RecoveryAction.REAUTHENTICATE
        NOT_FOUND, CONFLICT -> RecoveryAction.REFRESH_STATE
        RATE_LIMIT -> RecoveryAction.WAIT_AND_RETRY
        UPSTREAM, STORAGE, INTERNAL -> RecoveryAction.RETRY
        NETWORK -> RecoveryAction.CHECK_NETWORK
        CANCELLED -> RecoveryAction.NONE
    }

    companion object {
        private val byWireValue: Map<String, ErrorCategory> = entries.associateBy { it.wireValue }

        fun fromWireValue(value: String?): ErrorCategory? {
            val normalized = value?.trim()?.lowercase()?.takeIf { it.isNotEmpty() } ?: return null
            return byWireValue[normalized]
        }

        internal fun fromHttpStatus(status: Int?): ErrorCategory = when (status) {
            400, 422 -> VALIDATION
            401, 403 -> AUTH
            404 -> NOT_FOUND
            409 -> CONFLICT
            429 -> RATE_LIMIT
            499 -> CANCELLED
            502, 504 -> UPSTREAM
            503 -> NETWORK
            else -> INTERNAL
        }
    }
}

/** Actionable client recovery hint attached to a [CanonicalError], matching `nola_types::RecoveryAction`. */
enum class RecoveryAction(val wireValue: String) {
    NONE("none"),
    RETRY("retry"),
    EDIT_AND_RETRY("edit_and_retry"),
    REFRESH_STATE("refresh_state"),
    SWITCH_MODEL("switch_model"),
    CONFIGURE_MODEL("configure_model"),
    REAUTHENTICATE("reauthenticate"),
    RECONNECT_HOST("reconnect_host"),
    CHECK_NETWORK("check_network"),
    WAIT_AND_RETRY("wait_and_retry"),
    CANCEL_ACTIVE_TURN("cancel_active_turn");

    companion object {
        private val byWireValue: Map<String, RecoveryAction> = entries.associateBy { it.wireValue }

        fun fromWireValue(value: String?): RecoveryAction? {
            val normalized = value?.trim()?.lowercase()?.takeIf { it.isNotEmpty() } ?: return null
            return byWireValue[normalized]
        }
    }
}

/** Authoritative cross-platform error payload (`schema_version = 1`). */
data class CanonicalError(
    val schemaVersion: Int = CANONICAL_ERROR_SCHEMA_VERSION,
    val code: String,
    val category: ErrorCategory,
    val retryable: Boolean = category.defaultRetryable(),
    val recoveryAction: RecoveryAction = category.defaultRecoveryAction(),
    val userMessage: String = "",
    val debugDetail: String? = null,
    val retryAfterMs: Long? = null,
    val httpStatus: Int? = null,
    val requestId: String? = null,
)

/** Decodes [CanonicalError] wire payloads from HTTP/FFI JSON responses. */
object CanonicalErrorParser {
    private val json = Json { ignoreUnknownKeys = true }

    /**
     * Authoritative Rust Core error classification via `nola_core_classify_error_json`.
     * Returns `null` when running in host JVM unit tests without native `nola_core_jni`.
     */
    fun classifyWithCore(
        statusCode: Int?,
        rawBody: String,
        code: String? = null,
    ): CanonicalError? {
        if (!AgentCoreNative.isApplicationAvailable) return null
        val req = buildJsonObject {
            if (statusCode != null) put("status_code", statusCode)
            put("body", rawBody)
            if (!code.isNullOrBlank()) put("code", code)
        }
        val bytes = runCatching {
            AgentCoreNative.nativeClassifyError(req.toString().toByteArray(Charsets.UTF_8))
        }.getOrNull() ?: return null
        val obj = runCatching {
            json.parseToJsonElement(bytes.toString(Charsets.UTF_8)) as? JsonObject
        }.getOrNull() ?: return null
        return decodeObject(obj, statusCode, null, null)
    }

    /**
     * Parses a raw response body for a canonical error payload.
     * Prefers `error_detail` object first, then structured `error` object,
     * then a top-level canonical error object, and finally Core classification
     * when `httpStatus` is provided. Returns `null` on non-JSON or unrecognized bodies without throwing.
     */
    fun parseFromJson(rawBody: String, httpStatus: Int? = null): CanonicalError? {
        val trimmed = rawBody.trim()
        if (trimmed.isEmpty()) return null
        val root = runCatching { json.parseToJsonElement(trimmed) as? JsonObject }.getOrNull()
        if (root != null) {
            parseFromJsonObject(root, httpStatus)?.let { return it }
        }
        if (httpStatus != null) {
            classifyWithCore(httpStatus, trimmed)?.let { return it }
        }
        return null
    }

    /** Parses a decoded [JsonObject] for `error_detail`, structured `error`, or flat canonical fields. */
    fun parseFromJsonObject(root: JsonObject, httpStatus: Int? = null): CanonicalError? {
        val topRequestId = root.nonBlankString("request_id")
        val topErrorMessage = root.nonBlankString("error") ?: root.nonBlankString("message")

        val errorDetail = root["error_detail"] as? JsonObject
        if (errorDetail != null) {
            decodeObject(errorDetail, httpStatus, topRequestId, topErrorMessage)?.let { return it }
        }

        val errorObj = root["error"] as? JsonObject
        if (errorObj != null) {
            decodeObject(errorObj, httpStatus, topRequestId, null)?.let { return it }
        }

        if (root.containsKey("category") && root.nonBlankString("code") != null) {
            decodeObject(root, httpStatus, topRequestId, null)?.let { return it }
        }

        return null
    }

    private fun decodeObject(
        obj: JsonObject,
        fallbackHttpStatus: Int?,
        fallbackRequestId: String?,
        fallbackUserMessage: String?,
    ): CanonicalError? {
        val parsedCategory = ErrorCategory.fromWireValue(obj.nonBlankString("category"))
        val rawCode = obj.nonBlankString("code")
        if (parsedCategory == null && rawCode == null) return null

        val resolvedHttpStatus = obj.intValue("http_status") ?: fallbackHttpStatus
        val category = parsedCategory ?: ErrorCategory.fromHttpStatus(resolvedHttpStatus)
        val code = rawCode ?: category.wireValue
        val schemaVersion = obj.intValue("schema_version") ?: CANONICAL_ERROR_SCHEMA_VERSION
        val retryable = obj.booleanValue("retryable") ?: category.defaultRetryable()
        val recoveryAction = RecoveryAction.fromWireValue(obj.nonBlankString("recovery_action"))
            ?: category.defaultRecoveryAction()
        val userMessage = obj.nonBlankString("user_message")
            ?: obj.nonBlankString("message")
            ?: fallbackUserMessage
            ?: ""
        val debugDetail = obj.nonBlankString("debug_detail")
        val retryAfterMs = obj.longValue("retry_after_ms")
        val requestId = obj.nonBlankString("request_id") ?: fallbackRequestId

        return CanonicalError(
            schemaVersion = schemaVersion,
            code = code,
            category = category,
            retryable = retryable,
            recoveryAction = recoveryAction,
            userMessage = userMessage,
            debugDetail = debugDetail,
            retryAfterMs = retryAfterMs,
            httpStatus = resolvedHttpStatus,
            requestId = requestId,
        )
    }

    private fun JsonObject.nonBlankString(key: String): String? =
        (this[key] as? JsonPrimitive)
            ?.takeIf { it.isString }
            ?.contentOrNull
            ?.trim()
            ?.takeIf { it.isNotEmpty() }

    private fun JsonObject.intValue(key: String): Int? =
        (this[key] as? JsonPrimitive)
            ?.takeIf { !it.isString }
            ?.intOrNull

    private fun JsonObject.longValue(key: String): Long? =
        (this[key] as? JsonPrimitive)
            ?.takeIf { !it.isString }
            ?.longOrNull

    private fun JsonObject.booleanValue(key: String): Boolean? =
        (this[key] as? JsonPrimitive)
            ?.takeIf { !it.isString }
            ?.booleanOrNull
}

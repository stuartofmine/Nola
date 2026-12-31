// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.local

import com.nola.core.NolaJson
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerialName
import kotlinx.serialization.json.*

@Serializable
data class AndroidPrepareInPlaceResend(
    @SerialName("operation_id") val operationId: String,
    @SerialName("conversation_id") val conversationId: String,
    @SerialName("message_id") val messageId: String,
    @SerialName("expected_revision") val expectedRevision: Long,
    @SerialName("expected_message_revision") val expectedMessageRevision: Long,
    @SerialName("edited_text") val editedText: String,
    @SerialName("created_at_ms") val createdAtMs: Long,
)
@Serializable
data class AndroidPreparedInPlaceResend(
    @SerialName("run_id") val runId: String,
    @SerialName("user_message_id") val userMessageId: String,
)
internal fun AndroidApplicationRuntime.prepareInPlaceResend(input: AndroidPrepareInPlaceResend): AndroidPreparedInPlaceResend =
    NolaJson.Default.decodeFromJsonElement(execute(buildJsonObject {
        put("type", "prepare_in_place_resend"); put("input", Json.encodeToJsonElement(input))
    }))

internal fun AndroidApplicationRuntime.loadRunIdentity(runId: String): JsonObject? = try {
    executeQuery(buildJsonObject { put("type", "load_run_identity"); put("run_id", runId) })
        .takeUnless { it == JsonNull }?.jsonObject
} catch (failure: Exception) {
    if (failure.message?.contains("run_not_found") == true) null else throw failure
}

package com.nola.data.local

import com.nola.data.repository.ConversationProgress
import kotlinx.serialization.json.*

/** The optional identity/time fields are nullable; Host String/Vec inputs never are. */
internal fun remoteGoalControlInput(operationId: String, action: String, goalId: String?, token: String?,
    objective: String = "", constraints: List<String> = emptyList(), wakeAtEpochMs: Long? = null): JsonObject = buildJsonObject {
    require(operationId.isNotBlank() && action in setOf("start", "pause", "resume", "cancel", "schedule"))
    put("operationId", operationId); put("action", action)
    put("expectedGoalId", goalId?.let(::JsonPrimitive) ?: JsonNull)
    put("expectedControlToken", token?.let(::JsonPrimitive) ?: JsonNull)
    put("objective", objective); put("constraints", JsonArray(constraints.map(::JsonPrimitive)))
    put("wakeAtEpochMs", wakeAtEpochMs?.let(::JsonPrimitive) ?: JsonNull)
}

private fun JsonObject.boundToStore(epoch: String?): JsonObject {
    val savedEpoch = this["expected_source_store_epoch"]?.jsonPrimitive?.content
    require(savedEpoch == null || (savedEpoch.isNotBlank() && savedEpoch == epoch)) {
        "source_store_epoch_mismatch"
    }
    return if (epoch == null || epoch == savedEpoch) this
    else JsonObject(this + ("expected_source_store_epoch" to JsonPrimitive(epoch)))
}

/** Persists transport intent, never derives or owns Goal state. */
internal fun settleRemoteGoalReceipt(intent: JsonObject, hostId: String, progress: ConversationProgress,
    expectedSourceStoreEpoch: String? = null, clear: () -> Unit): Boolean {
    val original = intent["expected_source_store_epoch"]?.jsonPrimitive?.content
    if (original != null && original != expectedSourceStoreEpoch) return false
    require(intent["expected_host_id"] == JsonPrimitive(hostId) && intent["conversation_id"] == JsonPrimitive(progress.conversationId))
    val operationId = intent.getValue("control").jsonObject.getValue("operationId").jsonPrimitive.content
    val receipt = progress.goalControl?.appliedOperations?.get(operationId) ?: return false
    clear()
    receipt.rejection?.let { error(it) }
    return true
}

internal suspend fun submitRecoverableGoalControl(
    proposed: JsonObject?, hostId: String, conversationId: String,
    expectedSourceStoreEpoch: String? = null,
    read: () -> String?, write: (String?) -> Unit,
    observe: suspend () -> ConversationProgress,
    transport: suspend (JsonObject) -> JsonObject,
): ConversationProgress {
    val saved = read()
    val intent = (saved?.let { Json.parseToJsonElement(it).jsonObject } ?: requireNotNull(proposed))
        .boundToStore(expectedSourceStoreEpoch)
    require(intent.keys - "expected_source_store_epoch" == setOf("expected_host_id", "conversation_id", "control"))
    require(hostId.isNotBlank() && conversationId.isNotBlank())
    require(intent["expected_host_id"] == JsonPrimitive(hostId) &&
        intent["conversation_id"] == JsonPrimitive(conversationId)) { "Goal intent owner changed" }
    require(saved == null || proposed == null || intent == proposed.boundToStore(expectedSourceStoreEpoch)) { "An earlier Goal operation is unconfirmed" }
    val operationId = intent.getValue("control").jsonObject.getValue("operationId").jsonPrimitive.content
    require(operationId.isNotBlank())
    if (saved != intent.toString()) write(intent.toString())
    fun settled(progress: ConversationProgress) = settleRemoteGoalReceipt(intent, hostId, progress, expectedSourceStoreEpoch) { write(null) }
    if (saved != null) {
        val current = observe()
        if (settled(current)) return current
    }
    val response = transport(intent)
    require(expectedSourceStoreEpoch == null || response["source_store_epoch"] == null ||
        response["source_store_epoch"] == JsonPrimitive(expectedSourceStoreEpoch)) { "source_store_epoch_mismatch" }
    require(response["source_host_id"] == JsonPrimitive(hostId) &&
        response["conversationId"] == JsonPrimitive(conversationId) &&
        response["operationId"] == JsonPrimitive(operationId)) { "Goal response owner changed" }
    val authoritative = response["authoritative"]?.jsonPrimitive?.booleanOrNull
        ?: error("Goal response lacks authority")
    require(authoritative || response["controlPending"]?.jsonPrimitive?.booleanOrNull == true) {
        "Goal response is neither authoritative nor pending"
    }
    // Even an HTTP success/202 does not settle intent: only the Core operation ledger does.
    val progress = observe()
    settled(progress)
    return progress
}

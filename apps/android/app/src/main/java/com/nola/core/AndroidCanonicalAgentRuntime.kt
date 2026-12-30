package com.nola.core

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

enum class DeviceAgentInputOrigin(val wireValue: String) {
    INTERACTIVE_USER("interactive_user"),
    SCHEDULED_ACTION("scheduled_action"),
}

sealed interface DeviceAgentCoordinatorEvent {
    data class Admitted(val conversationId: String, val submissionId: String) : DeviceAgentCoordinatorEvent
    data class JournalPublications(val cursors: List<JsonObject>) : DeviceAgentCoordinatorEvent
    data class ModelRetry(val message: String) : DeviceAgentCoordinatorEvent
    data class PermissionRequested(val request: AndroidAgentPermissionRequest) : DeviceAgentCoordinatorEvent
    data class Completed(val seal: AndroidCanonicalRunTerminalSeal, val status: String? = null) : DeviceAgentCoordinatorEvent
}

internal fun normalizedPermissionInstruction(instruction: String): String {
    val text = instruction.trim()
    require(text.isNotEmpty() && text.toByteArray(Charsets.UTF_8).size <= 4096) {
        "Permission instruction must contain 1–4096 UTF-8 bytes"
    }
    return text
}

internal fun normalizedPermissionInstruction(
    requestId: String,
    history: List<AgentPermissionInstruction>,
    instruction: String,
): String {
    val text = normalizedPermissionInstruction(instruction)
    require(requestId.isNotBlank() && history.size < 16) {
        "Permission instruction history is full; choose approve or deny"
    }
    val total = history.sumOf {
        it.permissionRequestId.toByteArray(Charsets.UTF_8).size.toLong() +
            it.instruction.toByteArray(Charsets.UTF_8).size
    } + requestId.toByteArray(Charsets.UTF_8).size + text.toByteArray(Charsets.UTF_8).size
    require(total <= 16384) {
        "Permission instruction history exceeds 16 KiB; choose approve or deny"
    }
    return text
}

internal class AndroidScheduledPermissionWait(val conversationId: String, val pending: JsonObject) :
    Exception("Scheduled permission requires interactive review")

data class AndroidQueuedUserAdmission(
    val commandId: String,
    val leaseOwner: String,
    val deliveryAttempt: Long,
    val userMessageId: String,
)

data class AndroidCanonicalTurnDescriptor(
    val conversationId: String,
    val conversationTitle: String,
    val submissionId: String,
    val userMessageId: String,
    val userText: String,
    val userContentJson: String?,
    val assistantMessageId: String = "$submissionId:assistant",
    val contextSnapshotId: String? = null,
    val createdAtMs: Long = System.currentTimeMillis(),
    val automationLease: com.nola.data.local.AndroidAutomationLease? = null,
    val automationSpec: com.nola.data.local.AndroidAutomationSpec? = null,
    val expectedConfigurationRevision: Long? = null,
    val expectedParentMessageId: String? = null,
    val queuedUserAdmission: AndroidQueuedUserAdmission? = null,
    val editedResendOperationId: String? = null,
    val mainExpertSelection: JsonObject? = null,
    val queuedMessageId: String? = null,
)

/** A bounded canonical history window provides the complete typed journal owner. */
internal fun loadAndroidHistoryTerminal(
    identity: JsonObject,
    execute: (JsonObject) -> JsonElement,
): AndroidCanonicalRunTerminalSeal? {
    val conversation = identity.getValue("conversation_id").jsonPrimitive.content
    val run = identity.getValue("run_id").jsonPrimitive.content
    val assistant = identity.getValue("assistant_message_id").jsonPrimitive.content
    require(
        listOf(
            conversation,
            run,
            assistant,
            identity.getValue("source_store_epoch").jsonPrimitive.content,
        ).all { it.isNotBlank() },
    )
    val raw = execute(buildJsonObject {
        put("type", "local_assistant_run_terminal_seal")
        put("conversation_id", conversation)
        put("run_id", run)
    })
    if (raw == JsonNull) return null
    val seal = raw.jsonObject
    require(seal["identity"] == identity) { "Historical terminal source changed" }
    return loadAndroidCanonicalTerminalSeal(
        AndroidCanonicalTurnDescriptor(conversation, "", run, "", "", null, assistant),
        seal.getValue("core_session_id").jsonPrimitive.content,
    ) { raw }
}

/** A decoded source Store seal, not a client completion flag or trace projection. */
data class AndroidCanonicalRunTerminalSeal internal constructor(
    val conversationId: String,
    val runId: String,
    val assistantMessageId: String,
    val coreSessionId: String,
    val result: JsonObject,
    val resultDigest: String,
    val sealDigest: String,
)

internal fun loadAndroidCanonicalTerminalSeal(
    descriptor: AndroidCanonicalTurnDescriptor,
    coreSessionId: String,
    execute: (JsonObject) -> JsonElement,
): AndroidCanonicalRunTerminalSeal? {
    require(coreSessionId.isNotBlank())
    val value = execute(buildJsonObject {
        put("type", "local_assistant_run_terminal_seal")
        put("conversation_id", descriptor.conversationId)
        put("run_id", descriptor.submissionId)
    })
    if (value == JsonNull) return null
    val seal = value.jsonObject
    val identity = seal.getValue("identity").jsonObject
    val result = seal.getValue("result").jsonObject
    val resultDigest = seal.string("result_digest")
    val digest = seal.string("seal_digest")
    require(
        seal["protocol_version"]?.jsonPrimitive?.intOrNull == 1 &&
            identity.string("conversation_id") == descriptor.conversationId &&
            identity.string("run_id") == descriptor.submissionId &&
            identity.string("assistant_message_id") == descriptor.assistantMessageId &&
            !identity.string("source_store_epoch").isNullOrBlank() &&
            seal.getValue("admission").jsonObject["identity"] == identity &&
            seal.string("core_session_id") == coreSessionId &&
            result.string("conversation_id") == descriptor.conversationId &&
            result.string("run_id") == descriptor.submissionId &&
            result.hasValidRunResultStructure() &&
            result.getValue("value").jsonObject.string("kind") in
            setOf("answered", "action_completed", "delegation_accepted", "incomplete", "blocked", "cancelled", "failed") &&
            resultDigest?.matches(Regex("[0-9a-f]{64}")) == true &&
            digest?.matches(Regex("[0-9a-f]{64}")) == true,
    ) {
        "Committed terminal seal does not match the exact local Run owner"
    }
    return AndroidCanonicalRunTerminalSeal(
        descriptor.conversationId,
        descriptor.submissionId,
        descriptor.assistantMessageId,
        coreSessionId,
        result,
        checkNotNull(resultDigest),
        checkNotNull(digest),
    )
}

/** Resolve execution ownership from Core, never from the newest visible assistant. */
internal fun loadAndroidRecoveryDescriptor(
    conversationId: String,
    conversationTitle: String,
    expectedRunId: String,
    execute: (JsonObject) -> JsonElement,
): AndroidCanonicalTurnDescriptor {
    require(conversationId.isNotBlank() && expectedRunId.isNotBlank())
    val active = execute(buildJsonObject {
        put("type", "active_run")
        put("conversation_id", conversationId)
    }) as? JsonObject ?: error("Conversation has no active Run")
    require(active.string("run_id") == expectedRunId) { "The active recovery Run changed" }
    val assistant = active.string("assistant_message_id")?.takeIf(String::isNotBlank)
        ?: error("The active recovery Run has no admitted assistant owner")
    return AndroidCanonicalTurnDescriptor(
        conversationId = conversationId,
        conversationTitle = conversationTitle,
        submissionId = expectedRunId,
        assistantMessageId = assistant,
        userMessageId = "",
        userText = "",
        userContentJson = null,
    )
}

private fun JsonObject.string(key: String): String? =
    (this[key] as? JsonPrimitive)?.contentOrNull

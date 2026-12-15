package com.nola.data.local

import com.nola.util.DiagnosticLog as Log
import android.content.Context
import com.nola.core.AgentCoreNative
import com.nola.core.CoreAgentTurnClient
import com.nola.core.CoreAgentTurnSession
import com.nola.core.NolaJson
import com.nola.core.arr
import com.nola.core.nonBlankExactStr
import com.nola.core.obj
import com.nola.core.str
import com.nola.data.remote.api.RemoteSubmissionIdentity
import com.nola.data.remote.api.RemoteSubmissionIntent
import com.nola.data.remote.api.RemoteSubmissionReceipt
import com.nola.data.remote.api.decodeRemoteSubmissionIntent
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.domain.model.DataSourceUsageRecord
import com.nola.domain.model.McpServerConfig
import com.nola.domain.model.StructuredMemoryRecord
import com.nola.domain.model.UploadedContent
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.projection.ConversationProjectionV1Decoder
import com.nola.domain.projection.ConversationProjectionWindowV1
import dagger.hilt.android.qualifiers.ApplicationContext
import java.io.File
import java.security.MessageDigest
import java.time.Instant
import java.util.UUID
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

data class AndroidConversationAccess(
    val blockedGroups: Set<String> = emptySet(),
    val blockedTools: Set<String> = emptySet(),
    val blockedContextKinds: Set<String> = emptySet(),
)

/** Thin Android adapter for the canonical Application command boundary. */
@Singleton
class AndroidApplicationRuntime(
    context: Context,
    val databaseFile: File = defaultDatabaseFile(context),
) : AutoCloseable {
    @Inject
    constructor(@ApplicationContext context: Context) : this(context, defaultDatabaseFile(context))

    companion object {
        val isAvailable: Boolean get() = AgentCoreNative.isApplicationAvailable

        fun defaultDatabaseFile(context: Context): File =
            File(context.noBackupFilesDir, "nola-product.db")
    }

    private val applicationContext = context.applicationContext
    internal val expertHostFactory by lazy { AndroidExpertHostFactory(context.applicationContext, this) }
    private val json = NolaJson.Default
    private val rwLock = ReentrantReadWriteLock()
    @Volatile
    private var handle: Long

    private inline fun cmd(type: String, block: JsonObjectBuilder.() -> Unit = {}): JsonObject =
        buildJsonObject { put("type", type); block() }

    private inline fun exec(type: String, block: JsonObjectBuilder.() -> Unit = {}): JsonElement =
        execute(cmd(type, block))

    private inline fun query(type: String, block: JsonObjectBuilder.() -> Unit = {}): JsonElement =
        executeQuery(cmd(type, block))

    private inline fun mutate(
        type: String,
        requestId: String? = null,
        expectedRevision: Long? = null,
        block: JsonObjectBuilder.() -> Unit = {},
    ): JsonElement = submitMutation(cmd(type, block), requestId, expectedRevision)

    private inline fun execDomain(domain: String, action: String, block: JsonObjectBuilder.() -> Unit = {}): JsonElement =
        exec(domain) { put("command", cmd(action, block)) }

    private inline fun mutateDomain(domain: String, action: String, block: JsonObjectBuilder.() -> Unit = {}): JsonElement =
        mutate(domain) { put("command", cmd(action, block)) }

    private inline fun execAutomationRun(action: String, block: JsonObjectBuilder.() -> Unit = {}): JsonElement =
        execDomain("automation", "run") { put("command", cmd(action, block)) }

    private inline fun execAutomationDef(action: String, block: JsonObjectBuilder.() -> Unit = {}): JsonElement =
        execDomain("automation", "definition") { put("command", cmd(action, block)) }

    /** Core owns the worker and all leases; native only services its mailbox. */
    internal fun intelligenceIngest(input: ByteArray) = rwLock.write {
        AgentCoreNative.nativeApplicationIntelligenceIngest(handle, input)
    }

    internal fun intelligenceRecall(input: ByteArray) = rwLock.read {
        AgentCoreNative.nativeApplicationIntelligenceRecall(handle, input)
    }

    internal fun intelligenceSnapshot() = rwLock.read {
        AgentCoreNative.nativeApplicationIntelligenceSnapshot(handle)
    }

    internal fun intelligenceClear() = rwLock.write {
        AgentCoreNative.nativeApplicationIntelligenceClear(handle)
    }

    fun startChildPump(input: JsonObject): Long = rwLock.read {
        check(handle != 0L) { "Application is closed" }
        AgentCoreNative.nativeChildPumpStart(handle, input.toString().encodeToByteArray()).also {
            check(it != 0L) { "Core child pump did not start" }
        }
    }

    /** Start a unified Rust Core `AgentEngine` multi-step turn backed by this application store. */
    fun startAgentTurn(input: JsonObject): CoreAgentTurnSession = rwLock.read {
        check(handle != 0L) { "Application is closed" }
        CoreAgentTurnClient.start(handle, input)
    }

    private val submissionJournal = ApplicationSubmissionJournal(File(databaseFile.path + ".pending-commands.json")) { runId ->
        val identity = query("load_run_identity") { put("run_id", runId) }.jsonObject
        require(identity.keys == setOf("run_id", "conversation_id") && identity["run_id"] == JsonPrimitive(runId)) {
            "Run identity does not match the pending command"
        }
        requireNotNull(identity.nonBlankExactStr("conversation_id")) { "Run has no canonical conversation owner" }
    }

    // Distinct private namespace: ordinary queued renderer JSON is never
    // recovered through the trusted Host transport, even after a crash.
    private val expertHostJournal = ApplicationSubmissionJournal(
        File(databaseFile.path + ".expert-host-intents.json"),
        privateCommandScope = ::expertHostOperationScope,
    )
    private val recoveredReceipts = mutableListOf<JsonObject>()

    init {
        check(AgentCoreNative.isApplicationAvailable) { "Nola Application runtime is unavailable" }
        if (databaseFile.absoluteFile == defaultDatabaseFile(context).absoluteFile) {
            secureApplicationDirectory(context.noBackupFilesDir, context.dataDir)
        }
        databaseFile.parentFile?.mkdirs()
        handle = AgentCoreNative.nativeApplicationOpen(databaseFile.absolutePath.encodeToByteArray())
        if (handle == 0L) {
            val detail = runCatching { AgentCoreNative.nativeApplicationLastOpenError() }
                .getOrNull()
                ?.trim()
                ?.takeIf { it.isNotEmpty() }
            val message = if (detail != null) {
                "Unable to open Nola Application runtime: $detail"
            } else {
                "Unable to open Nola Application runtime"
            }
            android.util.Log.e("AndroidApplicationRuntime", message)
            throw IllegalStateException(message)
        }
        try {
            recoveredReceipts.addAll(retryPendingCommands())
        } catch (failure: Exception) {
            AgentCoreNative.nativeApplicationFree(handle)
            handle = 0L
            throw failure
        }
    }

    fun readHistoricalPart(owner: JsonObject, revision: Long): ConversationProjectionV1.HistoricalProjection? {
        val result = exec("read_historical_part") {
            put("owner", owner)
            put("expected_conversation_revision", revision)
            put("maximum_output_bytes", 32768)
        }
        return if (result == JsonNull) null else ConversationProjectionV1Decoder.decodeHistoricalProjection(result)
    }

    fun execute(command: JsonObject): JsonElement {
        if (ApplicationCommandEffect.isObservation(command)) return executeQuery(command)
        // A queue acknowledgement may be lost after the reducer committed. Use
        // its original Application receipt instead of reducing the input twice.
        val requestId = when (command.str("type")) {
            "reduce_and_commit_active_submission" ->
                command.obj("input")?.str("transition_id")?.let { "active-submission:$it" }
            "begin_queued_user_turn" -> {
                val input = command.getValue("input").jsonObject
                "queued-admission:${input.reqStr("command_id")}:${input.reqStr("delivery_attempt")}"
            }
            else -> null
        }
        return submitMutation(command, requestId)
    }

    internal fun mobileMcpHost(command: JsonObject): JsonObject {
        // Retain the store while I/O runs, without holding its native lock or
        // preventing lease renewal/cancellation on another coroutine.
        val retained = if (command["type"] == JsonPrimitive("cancel")) 0L else rwLock.read {
            check(handle != 0L) { "Application is closed" }
            AgentCoreNative.nativeMobileMcpRetain(handle).also { check(it != 0L) }
        }
        try {
            val bytes = checkNotNull(AgentCoreNative.nativeMobileMcpHost(retained, command.toString().encodeToByteArray()))
            val reply = Json.parseToJsonElement(bytes.decodeToString()).jsonObject
            check(reply["ok"] == JsonPrimitive(true)) {
                reply.obj("error")?.str("message") ?: "MCP Host rejected request"
            }
            return reply.getValue("result") as? JsonObject ?: JsonObject(emptyMap())
        } finally {
            if (retained != 0L) AgentCoreNative.nativeApplicationFree(retained)
        }
    }

    fun executeQuery(command: JsonObject): JsonElement = rwLock.read {
        require(ApplicationCommandEffect.isObservation(command)) { "Command is not an explicitly classified query" }
        terminalResult(transmitEnvelope(transportEnvelope(command), readOnly = true))
    }

    fun conversationAccess(conversationId: String, group: String? = null, allowed: Boolean = false): AndroidConversationAccess {
        val reply = exec(if (group == null) "get_conversation_access" else "set_conversation_access") {
            put("conversation_id", conversationId)
            if (group != null) { put("group", group); put("allowed", allowed) }
        }.jsonObject
        check(reply.reqStr("conversation_id") == conversationId)
        fun names(field: String) = reply.getValue(field).jsonArray.mapTo(mutableSetOf()) { it.jsonPrimitive.content }
        return AndroidConversationAccess(names("blocked"), names("blocked_tools"), names("blocked_context_kinds"))
    }

    fun conversationRuntimeSnapshot(conversationId: String): ConversationRuntimeSnapshot =
        ConversationRuntimeSnapshotDecoder.decode(
            conversationId,
            exec("conversation_runtime_snapshot") { put("conversation_id", conversationId) },
        )

    fun patchConversationControlState(
        conversationId: String,
        patch: ConversationControlPatch,
    ): ConversationRuntimeSnapshot = ConversationRuntimeSnapshotDecoder.decode(
        conversationId,
        exec("conversation_control_patch") {
            put("conversation_id", conversationId)
            put("patch", patch.toJsonObject())
        },
    )

    fun loadExecutionBackendsUsage(
        backendId: String? = null,
        refresh: Boolean = false,
    ): List<com.nola.data.remote.dto.ExecutionBackendUsageDto> {
        val response = executeQuery(
            kotlinx.serialization.json.buildJsonObject {
                put("type", "execution_backends_usage")
                backendId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("backend_id", it) }
                if (refresh) put("refresh", true)
            },
        )
        return com.nola.core.NolaJson.Lenient.decodeFromJsonElement(
            com.nola.data.remote.dto.ExecutionBackendsUsageResponseDto.serializer(),
            response,
        ).backends
    }

    data class ChatGptPlanModel(val id: String, val name: String)
    data class ChatGptPlanStatus(
        val state: String,
        val attemptId: String? = null,
        val authorizationUrl: String? = null,
        val account: String? = null,
        val error: String? = null,
        val models: List<ChatGptPlanModel> = emptyList(),
    )

    private fun decodeChatGptPlanStatus(raw: JsonObject): ChatGptPlanStatus {
        val modelsList = raw["models"]?.jsonArray?.mapNotNull { elem ->
            val obj = elem.jsonObject
            val id = obj.optStr("id") ?: return@mapNotNull null
            val name = obj.optStr("name") ?: id
            ChatGptPlanModel(id = id, name = name)
        }.orEmpty()
        return ChatGptPlanStatus(
            state = raw.optStr("state") ?: "signed_out",
            attemptId = raw.optStr("attemptId"),
            authorizationUrl = raw.optStr("authorizationUrl"),
            account = raw.optStr("account"),
            error = raw.optStr("error"),
            models = modelsList,
        )
    }

    fun chatgptPlanStatus(): ChatGptPlanStatus =
        decodeChatGptPlanStatus(exec("chatgpt_plan_status").jsonObject)

    fun chatgptPlanAction(action: String, attemptId: String? = null): ChatGptPlanStatus =
        decodeChatGptPlanStatus(
            exec("chatgpt_plan_action") {
                put("action", action)
                if (attemptId != null) {
                    put("body", kotlinx.serialization.json.buildJsonObject {
                        put("attemptId", attemptId)
                    })
                }
            }.jsonObject,
        )

    data class SystemSources(val allowed: Set<String>, val selectable: Set<String>, val configurationRevision: Long?)

    fun systemSources(conversationId: String, change: Pair<String, Boolean>? = null): SystemSources {
        val reply = exec(if (change == null) "get_conversation_system_sources" else "set_conversation_system_source") {
            put("conversation_id", conversationId)
            change?.let { (source, allowed) -> put("source", source); put("allowed", allowed) }
        }.jsonObject
        require(reply.reqStr("conversation_id") == conversationId)
        fun ids(key: String) = reply.getValue(key).jsonArray.mapTo(mutableSetOf()) { it.jsonPrimitive.content }
        return SystemSources(ids("allowed"), ids("selectable"), reply.optLong("configuration_revision"))
    }

    /** Lean v2 Application queries & mutations routed directly to Rust v2 `daemon::dispatch_command`. */
    fun v2Health(): JsonObject = query("health").jsonObject

    fun v2ListSessions(): JsonObject = query("sessions_list").jsonObject

    fun v2CreateSession(title: String = "New conversation", id: String? = null): JsonObject = mutate("session_create") {
        put("title", title)
        if (!id.isNullOrBlank()) put("id", id)
    }.jsonObject

    fun v2DeleteSession(id: String): JsonObject = mutate("session_delete") { put("id", id) }.jsonObject

    fun v2SearchMemory(query: String = "", limit: Int = 50): JsonObject = query("memory_search") {
        put("query", query); put("limit", limit)
    }.jsonObject

    fun v2SaveMemory(title: String, content: String, namespace: String = "default", id: String? = null): JsonObject =
        mutate("memory_save") {
            put("title", title); put("content", content); put("namespace", namespace)
            if (!id.isNullOrBlank()) put("id", id)
        }.jsonObject

    fun v2ListModuleRecords(kind: String): JsonObject = query("module_list") { put("kind", kind) }.jsonObject

    fun v2UpsertModuleRecord(kind: String, record: JsonObject): JsonObject =
        mutate("module_upsert") { put("kind", kind); put("record", record) }.jsonObject

    /** Only the native fresh Host factory calls this with its actual complete config. */
    internal fun attestEditedResendHostPolicy(target: String, config: JsonObject, submission: JsonObject): JsonObject = rwLock.read {
        check(handle != 0L) { "Application is closed" }
        val bytes = checkNotNull(
            AgentCoreNative.nativeApplicationAttestEditedResendHostPolicy(
                handle,
                target.encodeToByteArray(),
                buildJsonObject { put("core_config", config); put("submission", submission) }.toString().encodeToByteArray(),
            )
        ) { "Fresh resend policy attestation returned no receipt" }
        val envelope = Json.parseToJsonElement(bytes.decodeToString()).jsonObject
        check(envelope["ok"] == JsonPrimitive(true)) {
            envelope.obj("error")?.str("message") ?: "Fresh resend policy attestation rejected"
        }
        envelope.getValue("result").jsonObject
    }

    internal open class ExpertHostPending(val requestId: String, val reopenRequired: Boolean = false) :
        IllegalStateException("The original expert request is awaiting confirmation: $requestId")

    internal class ExpertHostRejected(val code: String, message: String) : IllegalStateException("$code: $message")

    internal class ExpertHostBlocked(val originalRequestId: String) :
        IllegalStateException("An earlier native Host request still requires confirmation; this new intent was not sent")

    /** Only a native factory builds these operations, never execute()/renderer JSON. */
    internal data class PendingExpertHostOperation(val requestId: String, val operation: JsonObject)

    internal fun pendingExpertHostOperations(authority: JsonObject): List<PendingExpertHostOperation> = rwLock.write {
        expertHostJournal.transaction {
            expertHostJournal.pending().mapNotNull { envelope ->
                require(envelope["protocol_version"] == JsonPrimitive(AgentCoreNative.nativeApplicationProtocolVersion())) {
                    "The pending native Host protocol is incompatible; the original intent was preserved"
                }
                require(envelope.getValue("command").jsonObject.getValue("type") == JsonPrimitive("native_expert_host_operation"))
                val operation = envelope.getValue("command").jsonObject.getValue("arguments").jsonObject.getValue("operation").jsonObject
                if (expertHostAuthority(operation) != authority) null
                else PendingExpertHostOperation(envelope.reqStr("request_id"), operation)
            }
        }
    }

    private fun expertHostAuthority(operation: JsonObject): JsonElement? =
        if (operation.str("kind") in setOf("admit", "admit_peer")) operation.getValue("context").jsonObject.let { capture ->
            buildJsonObject { put("actor", capture.getValue("actor")); put("request_host_id", capture.getValue("request_host_id")) }
        } else operation["authority"]

    internal fun pendingExpertHostMutation(kind: String, input: JsonElement, authority: JsonObject): JsonObject? = rwLock.write {
        require(kind in setOf("admit", "admit_peer", "prepare_edited_resend"))
        pendingExpertHostOperations(authority).filter {
            it.operation["kind"] == JsonPrimitive(kind) && it.operation["input"] == input
        }.also { require(it.size <= 1) { "The original Host intent is not unique" } }.singleOrNull()?.operation
    }

    internal fun executeExpertHostMutation(operation: JsonObject): JsonElement = rwLock.write {
        require(operation.str("kind") in setOf("admit", "prepare_edited_resend", "admit_peer", "prepare_peer_task", "abort_peer_task_preparation", "peer_task_action"))
        check(handle != 0L) { "Application is closed" }
        var activeRequest: JsonObject? = null
        try {
            expertHostJournal.transaction {
                // Close the preview→send race: a concurrent native factory may
                // have durably prepared this same business intent meanwhile.
                val authority = checkNotNull(expertHostAuthority(operation)).jsonObject
                val actualOperation = pendingExpertHostOperations(authority).filter {
                    it.operation["kind"] == operation["kind"] && expertHostIntentIdentity(it.operation) == expertHostIntentIdentity(operation)
                }.also { require(it.size <= 1) { "The original Host intent is not unique" } }.singleOrNull()?.operation ?: operation
                val request = expertHostJournal.prepare(
                    cmd("native_expert_host_operation") { put("operation", actualOperation) },
                    AgentCoreNative.nativeApplicationProtocolVersion(),
                    null,
                    null,
                )
                activeRequest = request
                val wire = buildJsonObject { put("request_id", request.getValue("request_id")); put("operation", actualOperation) }
                val response = try {
                    AgentCoreNative.nativeApplicationExpertHostOperation(handle, wire.toString().encodeToByteArray())
                } catch (_: Exception) {
                    throw ApplicationSubmissionJournal.PendingSubmission(
                        request.reqStr("request_id"),
                        "Native Host transport outcome is unavailable",
                    )
                }
                expertHostResult(
                    expertHostJournal.acceptExpertHostResponse(request, response) { result ->
                        when (actualOperation.reqStr("kind")) {
                            "admit" -> {
                                val manifest = Json.decodeFromJsonElement<AndroidExpertMessageManifest>(result)
                                require(
                                    Json.encodeToJsonElement(manifest.input) == actualOperation["input"] &&
                                        manifest.entries.map { it.participant } == manifest.input.selectedParticipants
                                )
                            }
                            "prepare_edited_resend" -> {
                                val prepared = Json.decodeFromJsonElement<AndroidPreparedExpertResend>(result)
                                require(Json.encodeToJsonElement(prepared.input) == actualOperation["input"] && prepared.entries.isNotEmpty())
                                prepared.entries.forEach { it.prepared.requireIdentity() }
                            }
                            "admit_peer", "prepare_peer_task", "peer_task_action", "abort_peer_task_preparation" ->
                                validateExpertPeerHostReceipt(actualOperation, result)
                            else -> error("Unknown private mutation")
                        }
                    },
                    definitiveMutation = true,
                )
            }
        } catch (pending: ApplicationSubmissionJournal.PendingSubmission) {
            if (activeRequest == null) throw ExpertHostBlocked(pending.requestId)
            throw ExpertHostPending(pending.requestId)
        }
    }

    internal fun executeExpertHostQuery(operation: JsonObject): JsonElement = rwLock.read {
        require(ApplicationCommandEffect.isExpertObservation(operation))
        check(handle != 0L) { "Application is closed" }
        val requestId = UUID.randomUUID().toString()
        val wire = buildJsonObject { put("request_id", requestId); put("operation", operation) }
        val response = checkNotNull(AgentCoreNative.nativeApplicationExpertHostOperation(handle, wire.toString().encodeToByteArray())) {
            "Expert Host query is unavailable"
        }
        val receipt = Json.parseToJsonElement(response.decodeToString(throwOnInvalidSequence = true)).jsonObject
        val returnedId = if (receipt["ok"] == JsonPrimitive(true)) receipt["request_id"] else receipt.obj("error")?.get("request_id")
        require(returnedId == JsonPrimitive(requestId)) { "Expert Host query receipt owner changed" }
        expertHostResult(receipt)
    }

    private fun expertHostResult(receipt: JsonObject, definitiveMutation: Boolean = false): JsonElement {
        if (receipt["ok"] == JsonPrimitive(true)) return receipt.getValue("result")
        val error = receipt.getValue("error").jsonObject
        if (error["outcome_pending"] == JsonPrimitive(true)) {
            throw ExpertHostPending(error.reqStr("request_id"), error["reopen_required"] == JsonPrimitive(true))
        }
        val code = error.reqStr("code")
        val message = when (code) {
            "expert_worker_unavailable" -> applicationContext.getString(com.nola.R.string.expert_host_expert_worker_unavailable)
            "configuration_unavailable" -> applicationContext.getString(com.nola.R.string.expert_host_configuration_unavailable)
            else -> error.reqStr("message")
        }
        if (definitiveMutation) throw ExpertHostRejected(code, message)
        throw RejectedMutation("$code: $message", code)
    }

    private fun transportEnvelope(command: JsonObject): JsonObject = buildJsonObject {
        put("protocol_version", AgentCoreNative.nativeApplicationProtocolVersion())
        put("client_id", submissionJournal.clientId)
        put("request_id", UUID.randomUUID().toString())
        put("command", buildJsonObject {
            put("type", command.getValue("type"))
            put("arguments", JsonObject(command.filterKeys { it != "type" }))
        })
    }

    class RejectedMutation(message: String, val code: String? = null) : IllegalStateException(message)

    class PendingMutation(val requestId: String) : IllegalStateException("Command outcome pending: $requestId")

    private fun <T> durableTransaction(block: () -> T): T = rwLock.write {
        submissionJournal.transaction(block)
    }

    /** Replays exact durable envelopes; accepted/unknown outcomes remain available for later retry. */
    fun retryPendingCommands(): List<JsonObject> = durableTransaction {
        check(handle != 0L) { "Nola Application runtime is closed" }
        submissionJournal.pending().forEach { request ->
            requireCurrentEnvelope(request)
            val wire = request.getValue("command").jsonObject
            val command = JsonObject(wire.getValue("arguments").jsonObject + ("type" to wire.getValue("type")))
            if (ApplicationCommandEffect.isObservation(command)) {
                submissionJournal.retireObservation(request)
                return@forEach
            }
            if (unknownEffectIntent(request) != null) return@forEach
            try {
                recoveredReceipts += acceptSubmission(request, recoverEnvelope(request))
            } catch (_: PendingMutation) {
                // A later retry must use this same client, request ID, and command.
            }
        }
        recoveredReceipts.toList().also { recoveredReceipts.clear() }
    }

    fun submitMutation(command: JsonObject, requestId: String? = null, expectedRevision: Long? = null): JsonElement = durableTransaction {
        check(handle != 0L) { "Nola Application runtime is closed" }
        val pendingIds = submissionJournal.pending().map { it["request_id"] }.toSet()
        val request = prepareSubmission(command, requestId, expectedRevision)
        terminalResult(
            acceptSubmission(
                request,
                if (request["request_id"] in pendingIds) recoverEnvelope(request) else transmitEnvelope(request),
            )
        )
    }

    private fun prepareSubmission(command: JsonObject, requestId: String?, expectedRevision: Long?): JsonObject = try {
        check(handle != 0L) { "Nola Application runtime is closed" }
        submissionJournal.prepare(command, AgentCoreNative.nativeApplicationProtocolVersion(), requestId, expectedRevision)
    } catch (pending: ApplicationSubmissionJournal.PendingSubmission) {
        throw PendingMutation(pending.requestId)
    }

    private fun transmitEnvelope(request: JsonObject, readOnly: Boolean = false): JsonObject {
        check(handle != 0L) { "Nola Application runtime is closed" }
        requireCurrentEnvelope(request)
        val response = try {
            AgentCoreNative.nativeApplicationSubmit(handle, request.toString().encodeToByteArray())
        } catch (error: Exception) {
            if (readOnly) {
                runCatching { Log.e("AndroidApplicationRuntime", "Read-only JNI submit failed", error) }
                throw error
            }
            throw PendingMutation(request.reqStr("request_id"))
        }
        return try {
            ApplicationReceiptValidation.decode(request, response, readOnly)
        } catch (pending: ApplicationSubmissionJournal.PendingSubmission) {
            throw PendingMutation(pending.requestId)
        }
    }

    private fun acceptSubmission(request: JsonObject, receipt: JsonObject): JsonObject = try {
        submissionJournal.acceptReceipt(request, receipt) { validated ->
            val intent = unknownEffectIntent(request)
            if (intent != null && validated.str("status") == "committed") {
                Json.decodeFromJsonElement<UnknownEffectRecoveryReply>(validated.getValue("result")).validate(intent.decision)
            }
        }
    } catch (pending: ApplicationSubmissionJournal.PendingSubmission) {
        throw PendingMutation(pending.requestId)
    }

    private fun recoverEnvelope(request: JsonObject): JsonObject {
        requireCurrentEnvelope(request)
        val lookup = transmitEnvelope(transportEnvelope(cmd("command_receipt") { put("request_id", request.getValue("request_id")) }))
        if (lookup.str("status") != "committed") throw PendingMutation(request.reqStr("request_id"))
        val result = lookup.getValue("result")
        if (result == JsonNull) return transmitEnvelope(request)
        val receipt = result as? JsonObject ?: throw PendingMutation(request.reqStr("request_id"))
        return ApplicationReceiptValidation.recovered(request, receipt)
    }

    private fun unknownEffectIntent(request: JsonObject): PendingUnknownEffectRecovery? {
        requireCurrentEnvelope(request)
        val command = request.getValue("command").jsonObject
        if (command.str("type") !in setOf("resolve_unknown_effect_recovery", "resolve_owned_task_recovery")) return null
        val decision = Json.decodeFromJsonElement<UnknownEffectRecoveryDecision>(command.getValue("arguments").jsonObject.getValue("input"))
        decision.validate()
        return PendingUnknownEffectRecovery(request.reqStr("request_id"), decision)
    }

    private fun requireCurrentEnvelope(request: JsonObject) {
        require(request["protocol_version"] == JsonPrimitive(AgentCoreNative.nativeApplicationProtocolVersion())) {
            "Pending Application command uses an incompatible protocol; the original intent was preserved"
        }
        require(request["client_id"] == JsonPrimitive(submissionJournal.clientId)) {
            "Pending Application command belongs to another client"
        }
    }

    fun inspectUnknownEffectRecovery(conversationId: String, runId: String, assistantMessageId: String): UnknownEffectRecoveryInspection? {
        val result = query("inspect_unknown_effect_recovery") {
            put("conversation_id", conversationId); put("expected_run_id", runId); put("assistant_message_id", assistantMessageId)
        }
        return if (result == JsonNull) null else Json.decodeFromJsonElement<UnknownEffectRecoveryInspection>(result)
            .also { it.validate(conversationId, runId, assistantMessageId) }
    }

    fun submitUnknownEffectDecision(decision: UnknownEffectRecoveryDecision, requestId: String): UnknownEffectRecoveryReply {
        decision.validate()
        val result = mutate("resolve_unknown_effect_recovery", requestId) { put("input", Json.encodeToJsonElement(decision)) }
        return Json.decodeFromJsonElement<UnknownEffectRecoveryReply>(result).also { it.validate(decision) }
    }

    fun pendingConversationCommand(conversationId: String): String? = durableTransaction {
        submissionJournal.pending().firstOrNull {
            val scope = ApplicationCommandScope.envelope(it)
            scope == ApplicationCommandScope.Global || scope == ApplicationCommandScope.Conversation(conversationId)
        }?.reqStr("request_id")
    }

    fun pendingOwnedTaskDecision(owner: JsonObject): PendingUnknownEffectRecovery? = durableTransaction {
        submissionJournal.pending().singleOrNull {
            val command = it.getValue("command").jsonObject
            command["type"] == JsonPrimitive("resolve_owned_task_recovery") &&
                command.getValue("arguments").jsonObject["owner"] == owner
        }?.let(::unknownEffectIntent)
    }

    fun pendingUnknownEffectDecision(conversationId: String): PendingUnknownEffectRecovery? = durableTransaction {
        submissionJournal.pending().mapNotNull(::unknownEffectIntent).singleOrNull { it.decision.conversationId == conversationId }
    }

    fun recoverPendingUnknownEffectDecision(expected: PendingUnknownEffectRecovery): UnknownEffectRecoveryReply = durableTransaction {
        val request = submissionJournal.pending().singleOrNull { it["request_id"] == JsonPrimitive(expected.requestId) }
            ?: throw PendingMutation(expected.requestId)
        require(unknownEffectIntent(request) == expected) { "Recovery intent owner changed" }
        val result = terminalResult(acceptSubmission(request, recoverEnvelope(request)))
        Json.decodeFromJsonElement<UnknownEffectRecoveryReply>(result).also { it.validate(expected.decision) }
    }

    private fun terminalResult(receipt: JsonObject): JsonElement = when (receipt.reqStr("status")) {
        "committed" -> receipt.getValue("result")
        "rejected" -> {
            val failure = receipt.getValue("error").jsonObject
            throw RejectedMutation(failure.str("message") ?: "Command rejected", failure.str("code"))
        }
        "conflict" -> {
            val conflict = receipt.getValue("conflict").jsonObject
            throw RevisionConflict(conflict.reqStr("scope_id"), conflict.reqLong("expected_revision"), conflict.reqLong("actual_revision"))
        }
        else -> error("Invalid terminal command receipt")
    }

    fun putProductSetting(key: String, valueJson: String, updatedAtMs: Long): CanonicalProductSetting =
        mutate("put_product_setting") {
            put("key", key); put("value_json", valueJson); put("updated_at_ms", updatedAtMs)
        }.jsonObject.toCanonicalProductSetting()

    fun productSetting(key: String): CanonicalProductSetting? =
        exec("get_product_setting") { put("key", key) }
            .takeUnless { it == JsonNull }?.jsonObject?.toCanonicalProductSetting()

    fun deleteProductSetting(key: String): Boolean =
        mutate("delete_product_setting") { put("key", key) }.extractOkBoolean()

    fun upsertModelProfile(profile: CanonicalModelProfile) {
        execDomain("model", "upsert_profile") { put("input", json.encodeToJsonElement(CanonicalModelProfile.serializer(), profile)) }
    }

    fun modelProfile(id: String): CanonicalModelProfile? =
        execDomain("model", "get_profile") { put("id", id) }
            .takeUnless { it == JsonNull }?.let { json.decodeFromJsonElement(CanonicalModelProfile.serializer(), it) }

    fun resetModelParameters(profileIds: List<String>, parametersJson: String, updatedAtMs: Long) {
        execDomain("model", "reset_parameters") {
            put("profile_ids", JsonArray(profileIds.map(::JsonPrimitive)))
            put("parameters_json", parametersJson)
            put("updated_at_ms", updatedAtMs)
        }
    }

    class RevisionConflict(val scope: String, val expected: Long, val actual: Long) :
        IllegalStateException("Revision conflict for $scope: expected $expected, actual $actual")

    fun configureModelParameters(
        profile: CanonicalModelProfile,
        expectedRevision: Long,
        requestId: String? = null,
    ): Long = durableTransaction {
        require(expectedRevision >= 0)
        val command = cmd("model") {
            put("command", cmd("configure_parameters") { put("input", json.encodeToJsonElement(CanonicalModelProfile.serializer(), profile)) })
        }
        val alreadyPending = submissionJournal.pending().isNotEmpty()
        val request = prepareSubmission(command, requestId, expectedRevision)
        val receipt = acceptSubmission(request, if (alreadyPending) recoverEnvelope(request) else transmitEnvelope(request))
        terminalResult(receipt)
        receipt.reqLong("committed_revision").also { check(it >= 0) { "Invalid committed revision" } }
    }

    fun replaceModelProfiles(
        provider: String, runtime: String, profiles: List<CanonicalModelProfile>,
        expectedRevisions: Map<String, Long>, updatedAtMs: Long,
    ) {
        execDomain("model", "replace_profiles") {
            put("provider", provider); put("runtime", runtime)
            put("expected_revisions", JsonObject(expectedRevisions.mapValues { (_, rev) -> JsonPrimitive(rev) }))
            put("profiles", JsonArray(profiles.map { json.encodeToJsonElement(CanonicalModelProfile.serializer(), it) }))
            put("updated_at_ms", updatedAtMs)
        }
    }

    fun listModelProfiles(): List<CanonicalModelProfile> =
        execDomain("model", "list_profiles").extractJsonArray("profiles", "items", "records")
            .map { json.decodeFromJsonElement(CanonicalModelProfile.serializer(), it) }

    fun deleteModelProfile(id: String, deletedAtMs: Long): Boolean =
        execDomain("model", "delete_profile") { put("id", id); put("deleted_at_ms", deletedAtMs) }.extractOkBoolean()

    fun pendingSyncChanges(limit: Int = 100): List<CanonicalSyncChange> =
        exec("pending_sync_changes") { put("limit", limit.coerceAtLeast(1)) }
            .extractJsonArray("changes", "items", "records").map { it.jsonObject.toCanonicalSyncChange() }

    fun resolveSyncChange(operationId: String, status: String, remoteCursor: Long?, resolvedAtMs: Long): Boolean =
        exec("resolve_sync_change") {
            put("operation_id", operationId); put("status", status)
            put("remote_cursor", remoteCursor); put("resolved_at_ms", resolvedAtMs)
        }.extractOkBoolean()

    fun syncCursor(replicaId: String): CanonicalSyncCursor? =
        exec("get_sync_cursor") { put("replica_id", replicaId) }
            .takeUnless { it == JsonNull }?.jsonObject?.toCanonicalSyncCursor()

    fun saveSyncCursor(replicaId: String, cursor: Long, updatedAtMs: Long): CanonicalSyncCursor =
        exec("save_sync_cursor") {
            put("replica_id", replicaId); put("cursor", cursor); put("updated_at_ms", updatedAtMs)
        }.jsonObject.toCanonicalSyncCursor()

    fun applyRemoteSyncPage(
        replicaId: String,
        changes: List<CanonicalRemoteSyncChange>,
        nextCursor: Long,
        appliedAtMs: Long,
    ): CanonicalRemoteSyncPageResult = exec("apply_remote_sync_page") {
        put("input", buildJsonObject {
            put("replica_id", replicaId)
            put("changes", JsonArray(changes.map { change ->
                buildJsonObject {
                    put("cursor", change.cursor); put("operation_id", change.operationId)
                    put("entity_type", change.entityType); put("entity_id", change.entityId)
                    put("revision", change.revision); put("deleted", change.deleted)
                    put("payload_json", change.payloadJson); put("created_at_ms", change.createdAtMs)
                }
            }))
            put("next_cursor", nextCursor); put("applied_at_ms", appliedAtMs)
        })
    }.jsonObject.toCanonicalRemoteSyncPageResult()

    private val dataSources by lazy {
        AndroidCanonicalDataSources(CanonicalDataSourceClient(::execute), File(databaseFile.parentFile, "data-source-content"))
    }

    fun saveDataSource(source: CustomDataSourceConfig) = dataSources.save(source)
    suspend fun refreshDataSource(source: CustomDataSourceConfig, read: suspend () -> CustomDataSourceConfig): CustomDataSourceConfig =
        dataSources.refresh(source, read)
    fun listDataSources(contentIds: Set<String>? = null): List<CustomDataSourceConfig> = dataSources.list(contentIds)
    fun deleteDataSource(id: String) = dataSources.delete(id)
    fun setDataSourceEnabled(id: String, enabled: Boolean) = dataSources.setEnabled(id, enabled)

    fun appendDataSourceUsage(record: DataSourceUsageRecord) {
        execDomain("data_source", "record_usage") {
            put("input", buildJsonObject {
                put("id", record.id); put("source_id", record.sourceId); put("source_title", record.sourceTitle)
                put("consumer", record.consumer); put("purpose", record.purpose)
                put("conversation_id", record.conversationId); put("disclosed_to_cloud", record.disclosedToCloud)
                put("metadata", buildJsonObject {}); put("used_at_ms", record.usedAt)
            })
        }
    }

    fun listDataSourceUsage(limit: Int = 200): List<DataSourceUsageRecord> =
        execDomain("data_source", "list_usage") { put("limit", limit) }
            .extractJsonArray("usage", "items", "records").map { value ->
                val r = value.jsonObject
                DataSourceUsageRecord(
                    id = r.reqStr("id"),
                    sourceId = r.reqStr("source_id"),
                    sourceTitle = r.reqStr("source_title"),
                    consumer = r.reqStr("consumer"),
                    purpose = r.reqStr("purpose"),
                    conversationId = r.optStr("conversation_id"),
                    disclosedToCloud = r.optStr("disclosed_to_cloud")?.toBooleanStrict() ?: false,
                    usedAt = r.reqLong("used_at_ms"),
                )
            }

    fun recallProfileMemories(query: String, limit: Int): List<StructuredMemoryRecord> =
        listOf("personal", "long_term", "user_preferences").flatMap { namespace ->
            execDomain("memory", "recall") {
                put("input", buildJsonObject {
                    put("binding", buildJsonObject { put("profile_id", "local") })
                    put("namespace", buildJsonObject {
                        put("kind", if (namespace == "personal") "personal" else "custom")
                        if (namespace != "personal") put("name", namespace)
                    })
                    put("scope", "global"); put("query", query); put("kind", JsonNull)
                    put("now_iso", Instant.now().toString()); put("limit", limit.coerceIn(1, 50))
                })
            }.extractJsonArray("memories", "items", "records").map(::decodeMemory)
        }

    private fun memoryCommitCommand(record: StructuredMemoryRecord): JsonObject {
        val intent = when (record.provenanceKind) {
            "explicit_user", "imported", "synced" -> record.provenanceKind
            else -> error("Automatic memory requires a Core quality assessment")
        }
        require(record.kind in setOf("preference", "identity", "decision", "project", "feedback", "reference", "other")) {
            "Unsupported memory kind: ${record.kind}"
        }
        return cmd("memory") {
            put("command", cmd("commit") {
                put("intent", intent)
                put("input", buildJsonObject {
                    put("proposed_at_ms", record.updatedAt); put("quality", JsonNull)
                    put("record", buildJsonObject {
                        put("id", record.id); put("owner", record.owner)
                        put("namespace", buildJsonObject {
                            if (record.namespace in setOf("personal", "workspace", "conversation")) put("kind", record.namespace)
                            else { put("kind", "custom"); put("name", record.namespace) }
                        })
                        put("scope", record.scope); put("kind", record.kind); put("content", record.content)
                        put("tags", JsonArray(record.tags.map(::JsonPrimitive)))
                        put("confidence", record.confidence); put("importance", record.confidence)
                        record.sensitivity?.let { put("sensitivity", it) }
                        put("supersedes", JsonArray(record.supersedes.map(::JsonPrimitive)))
                        put("retention", buildJsonObject {
                            put("mode", record.retention)
                            if (record.retention == "expires_at") {
                                put("expires_at", Instant.ofEpochMilli(requireNotNull(record.expiresAt)).toString())
                            }
                        })
                        put("provenance", buildJsonObject {
                            put("kind", record.provenanceKind)
                            put("source", requireNotNull(record.sourceReference) { "Memory source is required" })
                            put("observed_at", record.observedAt?.let { Instant.ofEpochMilli(it).toString() })
                        })
                    })
                })
            })
        }
    }

    fun upsertMemory(record: StructuredMemoryRecord): StructuredMemoryRecord =
        decodeMemory(submitMutation(memoryCommitCommand(record)))

    data class MemorySnapshot(val canonical: JsonArray, val records: List<StructuredMemoryRecord>)

    fun memorySnapshot(limit: Int = Int.MAX_VALUE): MemorySnapshot {
        val canonical = execDomain("memory", "list") { put("limit", limit) }
            .extractJsonArray("memories", "items", "records")
        return MemorySnapshot(canonical, canonical.map(::decodeMemory))
    }

    fun listMemories(limit: Int = Int.MAX_VALUE): List<StructuredMemoryRecord> = memorySnapshot(limit).records

    fun replaceMemories(expected: JsonArray, records: List<StructuredMemoryRecord>): MemorySnapshot {
        val existing = expected.associateBy { it.jsonObject.getValue("record").jsonObject.reqStr("id") }
        val candidates = records.map { record ->
            val original = existing[record.id]
            if (original != null && decodeMemory(original) == record) {
                buildJsonObject {
                    put("record", original.jsonObject.getValue("record"))
                    put("quality", JsonNull); put("proposed_at_ms", record.updatedAt)
                }
            } else {
                memoryCommitCommand(record).getValue("command").jsonObject.getValue("input")
            }
        }
        val committed = mutateDomain("memory", "replace") {
            put("expected", expected); put("candidates", JsonArray(candidates))
            put("intent", "explicit_user"); put("deleted_at_ms", System.currentTimeMillis())
        }.extractJsonArray("memories", "items", "records")
        return MemorySnapshot(committed, committed.map(::decodeMemory))
    }

    private fun decodeMemory(value: JsonElement): StructuredMemoryRecord {
        val envelope = value.jsonObject
        fun instant(v: JsonElement?): Long? = v?.takeUnless { it == JsonNull }?.let { elem ->
            val raw = (elem as? JsonPrimitive)?.contentOrNull ?: return@let null
            raw.toLongOrNull() ?: runCatching { Instant.parse(raw).toEpochMilli() }.getOrNull()
        }
        val wrapped = envelope.obj("record")
        if (wrapped != null) {
            val namespace = wrapped.getValue("namespace").jsonObject
            val provenance = wrapped.getValue("provenance").jsonObject
            val retention = wrapped.getValue("retention").jsonObject
            return StructuredMemoryRecord(
                id = wrapped.reqStr("id"),
                owner = wrapped.getValue("owner").jsonObject,
                namespace = if (namespace.reqStr("kind") == "custom") namespace.reqStr("name") else namespace.reqStr("kind"),
                scope = wrapped.reqStr("scope"),
                kind = wrapped.reqStr("kind"),
                content = wrapped.reqStr("content"),
                confidence = wrapped.reqStr("confidence").toDouble(),
                sensitivity = wrapped.optStr("sensitivity"),
                provenanceKind = provenance.reqStr("kind"),
                sourceReference = provenance.reqStr("source"),
                observedAt = instant(provenance["observed_at"]),
                createdAt = envelope.reqLong("created_at_ms"),
                updatedAt = envelope.reqLong("updated_at_ms"),
                retention = retention.reqStr("mode"),
                expiresAt = instant(retention["expires_at"]),
                tags = wrapped.getValue("tags").jsonArray.map { it.jsonPrimitive.content },
                supersedes = wrapped.getValue("supersedes").jsonArray.map { it.jsonPrimitive.content },
            )
        }
        val namespace = when (val ns = envelope["namespace"]) {
            is JsonObject -> if (ns.str("kind") == "custom") ns.str("name").orEmpty() else ns.str("kind").orEmpty()
            is JsonPrimitive -> ns.contentOrNull.orEmpty()
            else -> "general"
        }.ifBlank { "general" }
        val provenance = envelope.obj("provenance")
        val retentionObj = envelope.obj("retention")
        val createdAt = envelope.optLong("created_at_ms") ?: envelope.optLong("createdAtMs") ?: instant(envelope["created_at"]) ?: 0L
        val updatedAt = envelope.optLong("updated_at_ms") ?: envelope.optLong("updatedAtMs") ?: instant(envelope["updated_at"]) ?: createdAt
        return StructuredMemoryRecord(
            id = envelope.str("id").orEmpty(),
            owner = envelope.obj("owner") ?: JsonObject(emptyMap()),
            namespace = namespace,
            scope = envelope.str("scope") ?: "user",
            kind = envelope.str("kind") ?: "fact",
            content = envelope.str("content").orEmpty(),
            confidence = envelope.str("confidence")?.toDoubleOrNull() ?: 1.0,
            sensitivity = envelope.optStr("sensitivity"),
            provenanceKind = provenance?.str("kind") ?: envelope.str("provenance_kind") ?: "user",
            sourceReference = provenance?.str("source") ?: envelope.str("source") ?: "",
            observedAt = instant(provenance?.get("observed_at") ?: envelope["observed_at"]),
            createdAt = createdAt,
            updatedAt = updatedAt,
            retention = retentionObj?.str("mode") ?: envelope.str("retention") ?: "persistent",
            expiresAt = instant(retentionObj?.get("expires_at") ?: envelope["expires_at"]),
            tags = envelope.arr("tags")?.mapNotNull { (it as? JsonPrimitive)?.contentOrNull }.orEmpty(),
            supersedes = envelope.arr("supersedes")?.mapNotNull { (it as? JsonPrimitive)?.contentOrNull }.orEmpty(),
        )
    }

    fun deleteMemory(id: String, deletedAtMs: Long = System.currentTimeMillis()) {
        mutateDomain("memory", "delete") { put("id", id); put("deleted_at_ms", deletedAtMs) }
    }

    data class SkillEditorSnapshot(val record: JsonObject, val revision: Long)

    fun skillEditor(id: String): SkillEditorSnapshot? =
        execDomain("skill", "get_editor") { put("id", id) }
            .takeUnless { it == JsonNull }?.let(::decodeSkillEditor)

    private fun decodeSkillEditor(value: JsonElement): SkillEditorSnapshot {
        val envelope = value.jsonObject
        return SkillEditorSnapshot(
            envelope.getValue("record").jsonObject,
            envelope.reqLong("revision").also { require(it > 0) },
        )
    }

    fun configureUserSkill(
        original: SkillEditorSnapshot,
        name: String,
        content: String,
        description: String = original.record.reqStr("summary"),
    ): SkillEditorSnapshot {
        require(name.isNotBlank() && content.isNotBlank())
        // Preserve the complete canonical record, including non-builtin tool references.
        val input = JsonObject(original.record.toMutableMap().apply {
            remove("deleted_at_ms")
            put("display_name", JsonPrimitive(name))
            put("summary", JsonPrimitive(description))
            put("instructions_text", JsonPrimitive(content))
            if (original.record.reqStr("instructions_text") != content) {
                put("version", JsonPrimitive(UUID.randomUUID().toString()))
            }
            put("updated_at_ms", JsonPrimitive(System.currentTimeMillis()))
        })
        return decodeSkillEditor(mutateDomain("skill", "configure_user") {
            put("input", input); put("expected_revision", original.revision)
        })
    }

    fun setSkillEnabled(original: SkillEditorSnapshot, enabled: Boolean): SkillEditorSnapshot =
        decodeSkillEditor(mutateDomain("skill", "set_enabled_checked") {
            put("id", original.record.getValue("id"))
            put("enabled", enabled); put("expected_revision", original.revision)
            put("updated_at_ms", System.currentTimeMillis())
        })

    fun deleteUserSkill(original: SkillEditorSnapshot) {
        mutateDomain("skill", "delete_user_checked") {
            put("id", original.record.getValue("id"))
            put("expected_revision", original.revision)
            put("deleted_at_ms", System.currentTimeMillis())
        }
    }

    fun createUserSkill(skill: UploadedContent): SkillEditorSnapshot = decodeSkillEditor(writeNewSkill(skill))

    internal fun registerGithubSkill(prepared: JsonObject): SkillEditorSnapshot {
        require(prepared.reqStr("status") == "prepared")
        val id = prepared.reqStr("id")
        val reference = prepared.reqStr("instructions_ref")
        require(reference.startsWith("nola://github-skills/"))
        val skill = UploadedContent(
            resourceId = id,
            name = prepared.str("name") ?: id,
            content = prepared.reqStr("content"),
            description = prepared.reqStr("description"),
            version = prepared.reqStr("version"),
        )
        fun enableExisting(editor: SkillEditorSnapshot): SkillEditorSnapshot {
            require(editor.record.str("source") == "user" && editor.record.str("instructions_ref") == reference) {
                "The Skill ID $id is already in use by another source or revision"
            }
            return if (editor.record.reqStr("enabled") == "true") editor else setSkillEnabled(editor, true)
        }
        skillEditor(id)?.let { return enableExisting(it) }
        return try {
            decodeSkillEditor(writeNewSkill(skill, reference))
        } catch (error: RejectedMutation) {
            enableExisting(skillEditor(id) ?: throw error)
        }
    }

    private fun writeNewSkill(skill: UploadedContent, packageReference: String? = null): JsonElement {
        val id = skill.resourceId ?: UUID.randomUUID().toString()
        val now = System.currentTimeMillis()
        return mutateDomain("skill", "create_user") {
            put("input", buildJsonObject {
                put("id", id); put("source", "user"); put("version", skill.version ?: "user")
                put("display_name", skill.name); put("summary", skill.description); put("category", "user")
                put("instructions_ref", packageReference ?: "nola://android/skills/$id")
                put("instructions_text", skill.content)
                put("required_tools", JsonArray(skill.requiredTools.map { toolName ->
                    buildJsonObject { put("provider", "builtin"); put("tool_name", toolName) }
                }))
                put("default_mode", JsonNull); put("enabled", skill.enabled)
                put("created_at_ms", now); put("updated_at_ms", now)
            })
        }
    }

    fun listSkills(): List<UploadedContent> =
        decodeAndroidUserSkills(execDomain("skill", "list_editors").extractJsonArray("skills", "items", "records"))

    fun createMcpServer(server: McpServerConfig): McpEditorSnapshot = decodeMcpSnapshot(
        mutateDomain("mcp", "create") {
            put("id", server.serverId); put("display_name", server.name); put("enabled", server.enabled)
            put("configuration_json", json.encodeToString(server)); put("created_at_ms", System.currentTimeMillis())
        }
    )

    data class McpEditorSnapshot(val server: McpServerConfig, val revision: Long)

    fun listMcpServers(): List<McpServerConfig> = mcpEditorSnapshots().map { it.server }

    fun mcpEditorSnapshots(): List<McpEditorSnapshot> =
        execDomain("mcp", "list").extractJsonArray("servers", "items", "records").map(::decodeMcpSnapshot)

    private fun decodeMcpSnapshot(value: JsonElement): McpEditorSnapshot {
        val record = value.jsonObject
        val configuration = record.reqStr("configuration_json")
        val revision = record.reqLong("revision")
        return McpEditorSnapshot(
            json.decodeFromString<McpServerConfig>(configuration).copy(
                canonicalConfiguration = json.parseToJsonElement(configuration).jsonObject,
                canonicalRevision = revision,
                serverId = record.reqStr("id"),
                name = record.reqStr("display_name"),
                enabled = record.reqStr("enabled").toBooleanStrict(),
            ),
            revision,
        )
    }

    fun configureMcpServer(snapshot: McpEditorSnapshot, edited: McpServerConfig): McpEditorSnapshot {
        require(edited.serverId == snapshot.server.serverId) { "MCP editor cannot change server identity" }
        val configuration = requireNotNull(snapshot.server.canonicalConfiguration) {
            "Reload the MCP server before editing"
        }.toMutableMap()
        val before = json.parseToJsonElement(json.encodeToString(snapshot.server)).jsonObject
        val after = json.parseToJsonElement(json.encodeToString(edited)).jsonObject
        for (key in before.keys + after.keys) {
            if (before[key] != after[key]) {
                val value = after[key]
                if (value == null) configuration.remove(key) else configuration[key] = value
            }
        }
        return decodeMcpSnapshot(mutateDomain("mcp", "configure") {
            put("id", snapshot.server.serverId); put("expected_revision", snapshot.revision)
            put("display_name", edited.name); put("enabled", edited.enabled)
            put("configuration_json", JsonObject(configuration).toString())
            put("updated_at_ms", System.currentTimeMillis())
        })
    }

    fun deleteMcpServer(snapshot: McpEditorSnapshot) {
        mutateDomain("mcp", "delete_checked") {
            put("id", snapshot.server.serverId); put("expected_revision", snapshot.revision)
            put("deleted_at_ms", System.currentTimeMillis())
        }
    }

    fun enqueueAutomationRun(
        automationId: String,
        definitionRevision: Long,
        occurrenceKey: String,
        trigger: String,
        scheduledForMs: Long,
    ): CanonicalAutomationRun {
        require(definitionRevision > 0)
        val occurrenceId = automationOccurrenceId(automationId, occurrenceKey)
        loadAutomationRun(occurrenceId)?.let {
            require(it.automationId == automationId && it.occurrenceKey == occurrenceKey)
            return it
        }
        val now = System.currentTimeMillis()
        return execAutomationRun("enqueue") {
            put("input", buildJsonObject {
                put("id", occurrenceId); put("automation_id", automationId); put("definition_revision", definitionRevision)
                put("occurrence_key", occurrenceKey); put("trigger", trigger); put("status", "queued"); put("attempt", 0)
                put("worker_id", JsonNull); put("lease_token", JsonNull); put("lease_until_ms", JsonNull)
                put("scheduled_for_ms", scheduledForMs); put("started_at_ms", JsonNull); put("finished_at_ms", JsonNull)
                put("next_retry_at_ms", JsonNull); put("result_json", JsonNull); put("error_json", JsonNull)
                put("created_at_ms", now); put("updated_at_ms", now)
            })
        }.jsonObject.toCanonicalAutomationRun()
    }

    fun findAutomationOccurrence(automationId: String, occurrenceKey: String): CanonicalAutomationRun? =
        loadAutomationRun(automationOccurrenceId(automationId, occurrenceKey))?.also {
            require(it.automationId == automationId && it.occurrenceKey == occurrenceKey)
        }

    private fun automationOccurrenceId(automationId: String, occurrenceKey: String): String = "automation-run-" +
        MessageDigest.getInstance("SHA-256")
            .digest("$automationId\u0000$occurrenceKey".toByteArray(Charsets.UTF_8))
            .joinToString("") { "%02x".format(it.toInt() and 255) }

    fun claimAutomationRun(id: String, workerId: String, leaseToken: String, nowMs: Long, leaseUntilMs: Long): Boolean =
        execAutomationRun("claim") {
            put("id", id); put("worker_id", workerId); put("lease_token", leaseToken)
            put("now_ms", nowMs); put("lease_until_ms", leaseUntilMs)
        }.jsonPrimitive.content.toBoolean()

    fun heartbeatAutomationRun(id: String, leaseToken: String, nowMs: Long, leaseUntilMs: Long): Boolean =
        execAutomationRun("heartbeat") {
            put("id", id); put("lease_token", leaseToken); put("now_ms", nowMs); put("lease_until_ms", leaseUntilMs)
        }.jsonPrimitive.content.toBoolean()

    fun retryAutomationRun(id: String, leaseToken: String, nextRetryAtMs: Long, errorJson: String, updatedAtMs: Long): Boolean =
        execAutomationRun("retry") {
            put("id", id); put("lease_token", leaseToken); put("next_retry_at_ms", nextRetryAtMs)
            put("error_json", errorJson); put("updated_at_ms", updatedAtMs)
        }.jsonPrimitive.content.toBoolean()

    fun loadAutomationDefinition(id: String): AndroidAutomationDefinition? =
        execAutomationDef("get") { put("id", id) }.takeUnless { it == JsonNull }?.jsonObject?.let(::decodeAndroidAutomationDefinition)

    fun saveAutomationDefinition(
        id: String, name: String, enabled: Boolean, metadata: JsonObject,
        spec: AndroidAutomationSpec, expectedRevision: Long? = null,
    ): AndroidAutomationDefinition {
        val previous = execAutomationDef("get") { put("id", id) }.takeUnless { it == JsonNull }?.jsonObject
        val revision = previous?.reqLong("revision") ?: 0L
        val now = System.currentTimeMillis()
        require(expectedRevision == null || expectedRevision == revision) { "Automation definition changed" }
        val input = buildJsonObject {
            put("id", id); put("name", name); put("enabled", enabled)
            put("schedule_format", "nola.android.scheduled_action.v1"); put("revision", Math.addExact(revision, 1L))
            put("execution_spec", buildJsonObject { put("kind", "agent"); put("spec", spec.toJson()) })
            put("metadata_json", metadata.toString())
            put("created_at_ms", previous?.getValue("created_at_ms") ?: JsonPrimitive(now))
            put("updated_at_ms", now); put("deleted_at_ms", JsonNull)
        }
        val result = execAutomationDef(if (previous == null) "upsert" else "update_if_revision") {
            put("input", input)
            if (previous != null) put("expected_revision", revision)
        }
        return decodeAndroidAutomationDefinition(result.jsonObject)
    }

    fun deleteAutomationDefinition(id: String) {
        execAutomationDef("delete") { put("id", id); put("deleted_at_ms", System.currentTimeMillis()) }
    }

    fun observeAutomationExecution(occurrenceId: String): JsonObject =
        exec("observe_automation_execution") { put("occurrence_id", occurrenceId) }.jsonObject

    fun reconcileAutomationExecution(occurrenceId: String): JsonObject? =
        exec("reconcile_automation_execution") {
            put("occurrence_id", occurrenceId); put("reconciled_at_ms", System.currentTimeMillis())
        }.takeUnless { it == JsonNull }?.jsonObject

    fun observeAutomationWorker(lease: AndroidAutomationLease, detail: String) {
        exec("observe_automation_worker") {
            put("lease", lease.toJson())
            put("observation", buildJsonObject { put("kind", "disconnected"); put("detail", detail) })
            put("observed_at_ms", System.currentTimeMillis())
        }
    }

    fun acknowledgeAutomationNotification(occurrenceId: String, notificationId: String) {
        val acknowledged = exec("ack_automation_notification") {
            put("occurrence_id", occurrenceId); put("notification_id", notificationId)
            put("delivered_at_ms", System.currentTimeMillis())
        }
        check(acknowledged.jsonPrimitive.content == "true") { "Automation notification receipt was not acknowledged" }
    }

    fun loadAutomationRun(id: String): CanonicalAutomationRun? =
        execAutomationRun("load") { put("id", id) }.takeUnless { it == JsonNull }?.jsonObject?.toCanonicalAutomationRun()

    fun createConversation(id: String, title: String, createdAtMs: Long, updatedAtMs: Long, settingsJson: String?) {
        requireCreatedConversation(exec("create_conversation") {
            put("input", buildJsonObject {
                put("id", id); put("title", title); put("settings_json", settingsJson)
                put("created_at_ms", createdAtMs); put("updated_at_ms", updatedAtMs)
            })
        })
    }

    fun prepareRemoteSubmission(
        sourceHostId: String, clientId: String, conversationId: String, conversationTitle: String,
        submissionId: String, userText: String, userContentJson: String?, createdAtMs: Long,
        userMessageId: String = submissionId,
    ): RemoteSubmissionIntent = decodeRemoteSubmissionIntent(exec("prepare_remote_submission") {
        put("input", buildJsonObject {
            put("source_host_id", sourceHostId); put("client_id", clientId)
            put("conversation_id", conversationId); put("conversation_title", conversationTitle)
            put("submission_id", submissionId); put("user_message_id", userMessageId)
            put("user_part_id", "$userMessageId:text"); put("user_text", userText)
            put("user_content_json", userContentJson)
            put("assistant_message_id", "$submissionId:assistant")
            put("assistant_part_id", "$submissionId:assistant:text")
            put("context_checkpoint_id", JsonNull); put("created_at_ms", createdAtMs)
        })
    }.jsonObject)

    fun bindRemoteSubmissionRequest(identity: RemoteSubmissionIdentity, request: JsonObject) =
        decodeRemoteSubmissionIntent(exec("bind_remote_submission_request") {
            put("identity", identity.wire()); put("request", request)
        }.jsonObject)

    fun readRemoteSubmissionIntent(conversationId: String): RemoteSubmissionIntent? =
        exec("read_remote_submission_intent") { put("conversation_id", conversationId) }
            .takeUnless { it == JsonNull }?.jsonObject?.let(::decodeRemoteSubmissionIntent)

    fun abandonPreparedRemoteSubmission(identity: RemoteSubmissionIdentity) =
        decodeRemoteSubmissionIntent(exec("abandon_prepared_remote_submission") { put("identity", identity.wire()) }.jsonObject)

    fun readRemoteSubmissionRequest(identity: RemoteSubmissionIdentity, digest: String): JsonObject =
        exec("read_remote_submission_request") { put("identity", identity.wire()); put("request_digest", digest) }.jsonObject

    fun acceptRemoteSubmissionReceipt(receipt: RemoteSubmissionReceipt) =
        decodeRemoteSubmissionIntent(exec("accept_remote_submission_receipt") { put("receipt", receipt.wire) }.jsonObject)

    fun adoptObservedRemoteRun(receipt: RemoteSubmissionReceipt) {
        exec("adopt_observed_remote_run") { put("receipt", receipt.wire) }
    }

    fun loadConversation(id: String): CanonicalConversation? =
        exec("load_conversation") { put("conversation_id", id) }
            .takeUnless { it == JsonNull }?.jsonObject?.toCanonicalConversation()

    fun loadConversationHeader(id: String): CanonicalConversation? =
        exec("load_conversation") {
            put("conversation_id", id)
            put("header_only", true)
        }.takeUnless { it == JsonNull }?.jsonObject?.toCanonicalConversation()

    fun loadConversationSettingsJson(id: String): String? =
        exec("load_conversation_settings") { put("conversation_id", id) }
            .takeUnless { it == JsonNull }?.jsonPrimitive?.contentOrNull

    fun listRootConversationHeaders(): List<CanonicalConversation> {
        val result = mutableListOf<CanonicalConversation>()
        while (true) {
            val response = exec("list_root_conversations") {
                put("query", buildJsonObject {
                    put("project_root", JsonNull); put("non_empty", false)
                    put("limit", 1024); put("offset", result.size); put("directory_only", true)
                })
            }
            val page = (response as? JsonObject)?.get("conversations") as? JsonArray
                ?: response.extractJsonArray("conversations", "sessions", "items", "records")
            result += page.map { value ->
                val r = value.jsonObject
                val id = r.optStr("id") ?: r.reqStr("conversationId")
                val configRev = r.optLong("configurationRevision") ?: r.optLong("configuration_revision")
                val rev = r.optLong("revision") ?: 0L
                CanonicalConversation(
                    id = id,
                    title = r.optStr("title").orEmpty(),
                    createdAtMs = r.reqLong("created_at_ms"),
                    updatedAtMs = r.reqLong("updated_at_ms"),
                    settingsJson = r.optStr("settings_json"),
                    revision = rev,
                    configurationRevision = configRev,
                    isPinned = r["isPinned"]?.jsonPrimitive?.content?.toBooleanStrict() ?: false,
                    messages = emptyList(),
                )
            }
            if (page.size < 1024) return result
        }
    }

    fun loadConversationProjectionV1(id: String): ConversationProjectionV1 =
        ConversationProjectionV1Decoder.decode(exec("load_conversation_projection_v1") { put("conversation_id", id) })

    fun loadConversationProjectionWindowV1(
        id: String, beforeOrdinal: Long?, limit: Int, contentByteLimit: Int,
    ): ConversationProjectionWindowV1 = ConversationProjectionV1Decoder.decodeWindow(
        exec("load_conversation_projection_window_v1") {
            put("window_only", true)
            put("conversation_id", id)
            beforeOrdinal?.let { put("before_ordinal", it) }
            put("limit", limit); put("content_byte_limit", contentByteLimit)
        },
    )

    fun listConversations(): List<CanonicalConversationSummary> = listConversationSummaries("list_conversations")

    fun listRootConversations(): List<CanonicalConversationSummary> = listConversationSummaries("list_root_conversations")

    private fun listConversationSummaries(commandType: String): List<CanonicalConversationSummary> {
        val result = mutableListOf<CanonicalConversationSummary>()
        while (true) {
            val page = exec(commandType) {
                put("query", buildJsonObject {
                    put("project_root", JsonNull); put("non_empty", false)
                    put("limit", 1024); put("offset", result.size); put("directory_only", true)
                })
            }.extractJsonArray("sessions", "conversations", "items", "records")
            result += page.map { value ->
                val r = value.jsonObject
                CanonicalConversationSummary(r.reqStr("id"), r.reqStr("title"), r.reqLong("created_at_ms"), r.reqLong("updated_at_ms"))
            }
            if (page.size < 1024) return result
        }
    }

    fun renameConversation(id: String, title: String, updatedAtMs: Long) {
        exec("rename_conversation") { put("conversation_id", id); put("title", title); put("updated_at_ms", updatedAtMs) }
    }

    /** Only a first-message title can follow an edited first turn. Unknown existing titles belong to the user. */
    internal fun updateFirstMessageTitle(id: String, firstMessageId: String, title: String, verifiedHostHistory: Boolean = false): Boolean {
        val conversation = loadConversation(id) ?: return false
        val source = conversation.settingsJson?.let { json.parseToJsonElement(it).jsonObject.str("titleSource") }
        val followsFirstMessage = when (source) {
            "first_message", "automatic" -> true
            null -> conversation.title.isBlank()
            else -> false
        }
        if (!followsFirstMessage || title.isBlank() || title == conversation.title) return false
        if (!verifiedHostHistory && conversation.messages.firstOrNull { it.role == "user" }?.id != firstMessageId) return false
        return try {
            mutate("rename_conversation", expectedRevision = conversation.revision) {
                put("conversation_id", id); put("title", title)
                put("title_source", "first_message"); put("updated_at_ms", System.currentTimeMillis())
            }.extractOkBoolean()
        } catch (_: RevisionConflict) {
            false
        }
    }

    fun prepareContextCompaction(id: String): JsonObject =
        execDomain("context", "prepare_compaction") { put("conversation_id", id) }.jsonObject

    fun replaceContextSummary(source: JsonObject, summary: String) {
        check(execDomain("context", "replace_summary") {
            put("source", source); put("summary", summary); put("committed_at_ms", System.currentTimeMillis())
        }.extractOkBoolean())
    }

    fun selectConversationExecution(id: String, expectedRevision: Long, selection: JsonObject): ConfigurationCommitResult =
        decodeConfigurationCommit(exec("select_conversation_execution") {
            put("input", buildJsonObject {
                put("conversation_id", id); put("expected_revision", expectedRevision)
                put("selection", selection); put("updated_at_ms", System.currentTimeMillis())
            })
        })

    fun setConversationPermission(
        id: String, expectedRevision: Long, expectedRunId: String?,
        expectedSourceHostId: String?, profile: String,
    ): ConfigurationCommitResult = decodeConfigurationCommit(exec("set_conversation_permission") {
        put("conversation_id", id); put("expected_revision", expectedRevision)
        put("expected_run_id", expectedRunId?.let(::JsonPrimitive) ?: JsonNull)
        put("expected_source_host_id", expectedSourceHostId?.let(::JsonPrimitive) ?: JsonNull)
        put("profile", profile); put("updated_at_ms", System.currentTimeMillis())
    })

    fun patchConversationConfiguration(id: String, expectedRevision: Long, patchJson: String): ConfigurationCommitResult =
        decodeConfigurationCommit(exec("patch_conversation_configuration") {
            put("input", buildJsonObject {
                put("conversation_id", id); put("expected_revision", expectedRevision)
                put("patch_json", patchJson); put("updated_at_ms", System.currentTimeMillis())
            })
        })

    private fun decodeConfigurationCommit(result: JsonElement): ConfigurationCommitResult {
        val value = result.jsonObject
        return when (value.reqStr("status")) {
            "committed" -> ConfigurationCommitResult.Committed(value.getValue("snapshot").jsonObject)
            "conflict" -> ConfigurationCommitResult.Conflict(value.reqLong("expected_revision"), value.reqLong("actual_revision"))
            "not_found" -> ConfigurationCommitResult.NotFound(value.reqStr("conversation_id"))
            else -> error("Invalid configuration commit result")
        }
    }

    fun deleteConversation(id: String) {
        exec("delete_conversation") { put("conversation_id", id) }
    }

    fun v2RenderUiSurface(
        conversationId: String, surfaceId: String, summary: String, rootId: String,
        components: JsonArray, dataModel: JsonObject = JsonObject(emptyMap()),
    ): JsonObject = mutate("render_ui_surface", "v2-ui-render:$conversationId:$surfaceId:${System.nanoTime()}") {
        put("conversation_id", conversationId); put("surface_id", surfaceId); put("summary", summary)
        put("root_id", rootId); put("components", components); put("data_model", dataModel)
    }.jsonObject

    fun v2DeleteUiSurface(conversationId: String, surfaceId: String): JsonElement =
        mutate("delete_ui_surface", "v2-ui-delete:$conversationId:$surfaceId:${System.nanoTime()}") {
            put("conversation_id", conversationId); put("surface_id", surfaceId)
        }

    fun v2TruncateConversation(conversationId: String, fromSeq: Long): JsonObject =
        mutate("truncate_conversation", "v2-truncate:$conversationId:$fromSeq:${System.nanoTime()}") {
            put("conversation_id", conversationId); put("from_seq", fromSeq)
        }.jsonObject

    fun v2CompactConversation(conversationId: String): JsonObject =
        mutate("compact_conversation", "v2-compact:$conversationId:${System.nanoTime()}") {
            put("conversation_id", conversationId)
        }.jsonObject

    fun v2BranchConversation(conversationId: String): JsonObject =
        mutate("branch_conversation", "v2-branch:$conversationId:${System.nanoTime()}") {
            put("conversation_id", conversationId)
        }.jsonObject

    override fun close() = rwLock.write {
        if (handle != 0L) {
            AgentCoreNative.nativeApplicationFree(handle)
            handle = 0L
        }
    }
}

private fun JsonObject.reqStr(key: String): String = getValue(key).jsonPrimitive.content
private fun JsonObject.reqLong(key: String): Long = reqStr(key).toLong()
private fun JsonObject.reqInt(key: String): Int = reqStr(key).toInt()
private fun JsonObject.reqBool(key: String): Boolean = reqStr(key).toBoolean()
private fun JsonObject.optStr(key: String): String? = this[key]?.takeUnless { it == JsonNull }?.jsonPrimitive?.contentOrNull
private fun JsonObject.optLong(key: String): Long? = optStr(key)?.toLongOrNull()

internal fun JsonElement.extractJsonArray(vararg keys: String): JsonArray = when (this) {
    is JsonArray -> this
    is JsonObject -> keys.firstNotNullOfOrNull { key -> this[key] as? JsonArray } ?: JsonArray(emptyList())
    else -> JsonArray(emptyList())
}

internal fun JsonElement.extractOkBoolean(): Boolean = when (this) {
    is JsonPrimitive -> this.content.toBoolean()
    is JsonObject -> (this["ok"] as? JsonPrimitive)?.content?.toBooleanStrictOrNull() ?: true
    else -> false
}

data class CanonicalConversationMessage(
    val id: String,
    val role: String,
    val text: String,
    val metadataJson: String?,
    val createdAtMs: Long,
    val replyAttribution: com.nola.domain.model.ReplyAttribution? = null,
)

data class CanonicalConversation(
    val id: String,
    val title: String,
    val revision: Long,
    val createdAtMs: Long,
    val updatedAtMs: Long,
    val settingsJson: String?,
    val messages: List<CanonicalConversationMessage>,
    val configurationRevision: Long? = null,
    val isPinned: Boolean = false,
)

sealed interface ConfigurationCommitResult {
    data class Committed(val snapshot: JsonObject) : ConfigurationCommitResult
    data class Conflict(val expectedRevision: Long, val actualRevision: Long) : ConfigurationCommitResult
    data class NotFound(val conversationId: String) : ConfigurationCommitResult
    fun requireCommitted(): JsonObject = when (this) {
        is Committed -> snapshot
        is Conflict -> throw ConcurrentModificationException("Conversation configuration changed; your edit is retained")
        is NotFound -> error("Conversation is missing: $conversationId")
    }
}

data class CanonicalConversationSummary(
    val id: String,
    val title: String,
    val createdAtMs: Long,
    val updatedAtMs: Long,
)

data class CanonicalProductSetting(
    val key: String,
    val valueJson: String,
    val revision: Long,
    val updatedAtMs: Long,
)

@Serializable
data class CanonicalModelProfile(
    val id: String,
    @SerialName("display_name") val displayName: String,
    val provider: String,
    @SerialName("model_name") val modelName: String,
    val runtime: String,
    @SerialName("source_json") val sourceJson: String,
    @SerialName("parameters_json") val parametersJson: String,
    val selected: Boolean,
    val enabled: Boolean,
    val revision: Long,
    @SerialName("created_at_ms") val createdAtMs: Long,
    @SerialName("updated_at_ms") val updatedAtMs: Long,
    @SerialName("deleted_at_ms") val deletedAtMs: Long? = null,
)

data class CanonicalSyncChange(
    val localSequence: Long,
    val operationId: String,
    val entityType: String,
    val entityId: String,
    val revision: Long,
    val deleted: Boolean,
    val payloadJson: String,
    val status: String,
    val remoteCursor: Long?,
    val createdAtMs: Long,
    val resolvedAtMs: Long?,
)

data class CanonicalSyncCursor(val replicaId: String, val cursor: Long, val updatedAtMs: Long)

data class CanonicalRemoteSyncChange(
    val cursor: Long,
    val operationId: String,
    val entityType: String,
    val entityId: String,
    val revision: Long,
    val deleted: Boolean,
    val payloadJson: String,
    val createdAtMs: Long,
)

data class CanonicalRemoteSyncPageResult(val applied: Int, val skipped: Int, val cursor: Long)

private fun JsonObject.toCanonicalSyncChange() = CanonicalSyncChange(
    localSequence = reqLong("local_sequence"),
    operationId = reqStr("operation_id"),
    entityType = reqStr("entity_type"),
    entityId = reqStr("entity_id"),
    revision = reqLong("revision"),
    deleted = reqBool("deleted"),
    payloadJson = reqStr("payload_json"),
    status = reqStr("status"),
    remoteCursor = optLong("remote_cursor"),
    createdAtMs = reqLong("created_at_ms"),
    resolvedAtMs = optLong("resolved_at_ms"),
)

private fun JsonObject.toCanonicalSyncCursor() =
    CanonicalSyncCursor(reqStr("replica_id"), reqLong("cursor"), reqLong("updated_at_ms"))

private fun JsonObject.toCanonicalRemoteSyncPageResult() =
    CanonicalRemoteSyncPageResult(reqInt("applied"), reqInt("skipped"), reqLong("cursor"))

private fun JsonObject.toCanonicalProductSetting() =
    CanonicalProductSetting(reqStr("key"), reqStr("value_json"), reqLong("revision"), reqLong("updated_at_ms"))

data class CanonicalAutomationRun(
    val id: String,
    val definitionRevision: Long,
    val automationId: String,
    val occurrenceKey: String,
    val trigger: String,
    val status: String,
    val attempt: Long,
    val scheduledForMs: Long,
    val nextRetryAtMs: Long?,
    val resultJson: String?,
    val errorJson: String?,
)

private fun JsonObject.toCanonicalAutomationRun() = CanonicalAutomationRun(
    id = reqStr("id"),
    definitionRevision = reqLong("definition_revision"),
    automationId = reqStr("automation_id"),
    occurrenceKey = reqStr("occurrence_key"),
    trigger = reqStr("trigger"),
    status = reqStr("status"),
    attempt = reqLong("attempt"),
    scheduledForMs = reqLong("scheduled_for_ms"),
    nextRetryAtMs = optLong("next_retry_at_ms"),
    resultJson = optStr("result_json"),
    errorJson = optStr("error_json"),
)

private fun JsonObject.toCanonicalConversation(): CanonicalConversation {
    val root = obj("conversation") ?: this
    val rawMessages = (this["messages"] ?: root["messages"]) as? JsonArray ?: JsonArray(emptyList())
    return CanonicalConversation(
        id = root.reqStr("id"),
        isPinned = root["isPinned"]?.jsonPrimitive?.content?.toBooleanStrict() ?: false,
        title = root.optStr("title").orEmpty(),
        revision = root.optLong("revision") ?: 0L,
        configurationRevision = root.optLong("configuration_revision") ?: root.optLong("configurationRevision") ?: 0L,
        createdAtMs = root.optLong("created_at_ms") ?: root.optLong("createdAtMs") ?: 0L,
        updatedAtMs = root.optLong("updated_at_ms") ?: root.optLong("updatedAtMs") ?: 0L,
        settingsJson = root.optStr("settings_json") ?: root.optStr("settingsJson") ?: optStr("settings_json") ?: optStr("settingsJson"),
        messages = rawMessages.map { messageValue ->
            val message = messageValue.jsonObject
            val textPart = message.arr("parts")?.mapNotNull { it as? JsonObject }?.firstOrNull { it.str("kind") == "text" }
            val text = textPart?.str("content_text") ?: message.optStr("content").orEmpty()
            CanonicalConversationMessage(
                id = message.reqStr("id"),
                role = message.reqStr("role"),
                text = text,
                metadataJson = textPart?.optStr("content_json"),
                createdAtMs = message.optLong("created_at_ms") ?: message.optLong("createdAtMs") ?: 0L,
                replyAttribution = com.nola.domain.model.ReplyAttribution.parseOptionalFromMessageJson(message),
            )
        },
    )
}

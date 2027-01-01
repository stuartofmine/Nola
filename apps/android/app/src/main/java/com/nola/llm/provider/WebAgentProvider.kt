package com.nola.llm.provider

import com.nola.data.remote.dto.VerifyNodes
import com.nola.data.remote.dto.HostConversationProject
import com.nola.data.remote.dto.WorkerTask
import com.nola.data.remote.dto.WorkerTarget
import com.nola.data.remote.dto.WorkerInvitation
import com.nola.data.remote.dto.WorkerAccess
import com.nola.data.remote.dto.VerifyRun
import com.nola.data.remote.dto.VerifyRunSummary
import com.nola.data.remote.dto.VerifyDecision
import android.util.Base64
import com.nola.core.*
import com.nola.data.local.*
import com.nola.data.remote.api.*
import com.nola.data.remote.dto.*
import com.nola.data.remote.mobile_crypto.MobileCrypto
import com.nola.data.remote.sse.SseEvent
import com.nola.data.repository.*
import com.nola.domain.model.*
import com.nola.llm.LlmClient
import com.nola.util.redactHostToolText
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import java.util.*
import javax.inject.*
import kotlin.time.Duration

private val CONVERSATION_ID_REGEX = Regex("[a-zA-Z0-9_-]+")
private val PERMISSION_CONFIG_KEYS = setOf("conversation_id", "configuration_revision", "permission_profile", "settings", "owner", "state", "active_run_id", "active_policy")
private val PERMISSION_PROFILES = setOf("workspace_auto", "cautious", "allow_all")
private val PERMISSION_PROFILES_NULLABLE = PERMISSION_PROFILES + "null"
private val EXPERT_READ_OPS = setOf("directory", "role_templates", "read", "for_conversation", "child_conversations", "child_history")
private val EXPERT_WRITE_OPS = setOf("rejoin", "configure_agent")
private val EXPERT_HISTORY_OPS = setOf("child_conversations", "child_history", "for_conversation")

fun interface WebAgentDeviceToolResolver {
    fun resolve(
        allowedCapabilities: Set<String>,
        identity: AgentCoreRuntimeIdentity,
        resultEgressAuthorized: Boolean,
        permissionMode: AndroidAgentPermissionMode,
    ): List<JsonElement>
}

@Singleton
class WebAgentProvider @Inject constructor(
    internal val webHostApi: WebHostApiService,
) : LlmClient {
    private val uiJson = NolaJson.WireWithNulls

    data class Config(
        val hostBaseUrl: String,
        val token: String,
        val timezone: String = TimeZone.getDefault().id,
        val language: String = Locale.getDefault().toLanguageTag(),
        val maxIterations: Int = 0,
        val nativeAppHostId: String = "",
        val allowLocalDevTools: Boolean = false,
        val expectedHostId: String = "",
        val clientId: String = "",
        val pinnedCertificateSha256: String = "",
    )

    var config: Config? = null
    private var summaryHost: AuxiliaryHost? = null

    suspend fun freezeSummaryModel(): WebAgentProvider {
        val captured = checkNotNull(config).copy()
        val host = AuxiliaryHost(webHostApi, captured.hostBaseUrl, captured.token, captured.expectedHostId, captured.pinnedCertificateSha256)
        host.prepare()
        return WebAgentProvider(webHostApi).apply { config = captured; summaryHost = host }
    }

    internal fun frozenSummaryClient(): Pair<LlmClient, String> {
        val captured = checkNotNull(config).copy()
        return WebAgentProvider(webHostApi).apply { config = captured } to captured.toString()
    }

    suspend fun goalControl(request: JsonObject, configuration: Config): JsonObject {
        require(request["expected_host_id"]?.jsonPrimitive?.content == configuration.expectedHostId)
        return webHostApi.goalControl(configuration.hostBaseUrl, configuration.token, request, configuration.pinnedCertificateSha256)
    }

    /** Acts on work handed to other agents on that computer. */
    suspend fun controlDispatch(action: String, id: String, prompt: String?, configuration: Config): JsonObject =
        webHostApi.controlDispatch(configuration.hostBaseUrl, configuration.token, action, id, prompt, configuration.pinnedCertificateSha256)

    suspend fun conversationProgress(
        conversationId: String, configuration: Config, expectedSourceStoreEpoch: String? = null,
    ): ConversationProgress {
        require(configuration.expectedHostId.isNotBlank() && conversationId.isNotBlank())
        val response = webHostApi.conversationProgress(
            configuration.hostBaseUrl, configuration.token,
            buildJsonObject {
                put("expected_host_id", configuration.expectedHostId)
                put("conversation_id", conversationId)
                put("include_tasks", true)
                put("locale", Locale.getDefault().toLanguageTag())
                expectedSourceStoreEpoch?.let {
                    require(it.isNotBlank())
                    put("expected_source_store_epoch", it)
                }
            },
            configuration.pinnedCertificateSha256,
        )
        return ConversationProgressRepository.decodeRemote(conversationId, configuration.expectedHostId, response)
    }

    suspend fun submissionFrontier(conversationId: String, owner: RemoteRunKey?, displayedParentMessageId: String?, configuration: Config): RemoteSubmissionFrontier {
        val request = remoteSubmissionFrontierRequest(configuration.expectedHostId, configuration.clientId, conversationId, owner)
        val response = webHostApi.submissionFrontier(configuration.hostBaseUrl, configuration.token, request, configuration.pinnedCertificateSha256)
        return decodeRemoteSubmissionFrontier(response, configuration.expectedHostId, configuration.clientId, conversationId, displayedParentMessageId)
    }

    internal fun conversationPins(configuration: Config) = HostConversationPins(webHostApi, configuration)

    suspend fun permissionConfiguration(
        owner: RemoteRunKey, configuration: Config, expectedRevision: Long? = null,
        profile: AndroidAgentPermissionMode? = null, minimumPolicyRevision: Long? = null,
    ): JsonObject {
        require(configuration.expectedHostId.isNotBlank() && configuration.clientId.isNotBlank() &&
            (expectedRevision == null || expectedRevision in 0 until Long.MAX_VALUE) && (expectedRevision == null) == (profile == null))
        val response = webHostApi.permissionConfiguration(configuration.hostBaseUrl, configuration.token, buildJsonObject {
            put("operation", if (profile == null) "read" else "patch")
            put("expected_host_id", configuration.expectedHostId); put("client_id", configuration.clientId)
            put("conversation_id", owner.conversationId); put("expected_run_id", owner.runId); put("assistant_message_id", owner.assistantMessageId)
            minimumPolicyRevision?.let { put("minimum_policy_revision", it) }
            expectedRevision?.let { put("expected_revision", it) }; profile?.let { put("permission_profile", it.wireValue) }
        }, configuration.pinnedCertificateSha256)
        require(response["source_host_id"]?.jsonPrimitive?.content == configuration.expectedHostId)
        val result = response["result"] as? JsonObject ?: error("Host permission configuration is missing")
        require(result.keys == PERMISSION_CONFIG_KEYS && result["conversation_id"]?.jsonPrimitive?.content == owner.conversationId)
        val revision = result["configuration_revision"]?.jsonPrimitive?.content?.toLongOrNull() ?: error("Host configuration revision is missing")
        require(revision > 0 && result["permission_profile"]?.jsonPrimitive?.content in PERMISSION_PROFILES_NULLABLE)
        val activeRun = result["active_run_id"]?.jsonPrimitive?.content?.takeUnless { it == "null" }
        require((activeRun == null || activeRun == owner.runId) && result["state"]?.jsonPrimitive?.content in setOf("inactive", "pending", "active"))
        val permissionOwner = result["owner"] as? JsonObject ?: error("Permission owner is missing")
        val ownerKind = permissionOwner["kind"]?.jsonPrimitive?.content
        require(ownerKind in setOf("inactive", "local", "remote"))
        when (ownerKind) {
            "inactive" -> require(activeRun == null && result["state"]?.jsonPrimitive?.content == "inactive")
            "local" -> require(permissionOwner["run_id"]?.jsonPrimitive?.content == activeRun && activeRun == owner.runId &&
                permissionOwner["assistant_message_id"]?.jsonPrimitive?.content == owner.assistantMessageId)
            "remote" -> {
                val id = permissionOwner["identity"] as? JsonObject ?: error("Remote permission identity is missing")
                require(id["source_host_id"]?.jsonPrimitive?.content == configuration.expectedHostId &&
                    id["client_id"]?.jsonPrimitive?.content == configuration.clientId &&
                    id["conversation_id"]?.jsonPrimitive?.content == owner.conversationId &&
                    id["submission_id"]?.jsonPrimitive?.content == owner.runId && activeRun == owner.runId &&
                    id["assistant_message_id"]?.jsonPrimitive?.content == owner.assistantMessageId)
            }
        }
        val policy = result["active_policy"] as? JsonObject
        require(policy != null || result["active_policy"] == JsonNull)
        if (policy != null) require(policy["run_id"]?.jsonPrimitive?.content == owner.runId && activeRun == owner.runId &&
            (policy["configuration_revision"]?.jsonPrimitive?.content?.toLongOrNull() ?: 0) in 1..revision &&
            policy["profile"]?.jsonPrimitive?.content in PERMISSION_PROFILES)
        if (profile != null) require(result["permission_profile"]?.jsonPrimitive?.content == profile.wireValue && revision == checkNotNull(expectedRevision) + 1)
        return result
    }

    private inline fun <T> withConfig(configuration: Config?, block: (Config) -> T): T =
        block(checkNotNull(configuration) { "Web Agent Host is not configured" }.copy())

    private suspend fun generativeUiResult(operation: String, configuration: Config, body: JsonObjectBuilder.(Config) -> Unit): JsonElement {
        val captured = configuration.copy()
        require(captured.expectedHostId.isNotBlank())
        val response = webHostApi.generativeUi(
            captured.hostBaseUrl, captured.token, operation,
            buildJsonObject { put("expected_host_id", captured.expectedHostId); body(captured) },
            captured.pinnedCertificateSha256,
        )
        require(response["source_host_id"]?.jsonPrimitive?.content == captured.expectedHostId)
        return response.getValue("result")
    }

    suspend fun idleUiQueueHead(conversationId: String, configuration: Config, expectedSourceStoreEpoch: String): RemoteUiQueueState {
        require(expectedSourceStoreEpoch.isNotBlank() && configuration.clientId.isNotBlank())
        val result = generativeUiResult("queued-input", configuration) { c ->
            put("expected_source_store_epoch", expectedSourceStoreEpoch); put("conversation_id", conversationId); put("client_id", c.clientId)
        }
        return decodeRemoteUiQueue(result.jsonObject, configuration.expectedHostId, configuration.clientId, conversationId)
    }

    suspend fun cancelQueuedUiInput(receipt: RemoteSubmissionReceipt, configuration: Config, expectedSourceStoreEpoch: String) {
        require(expectedSourceStoreEpoch.isNotBlank() && receipt.identity.sourceHostId == configuration.expectedHostId &&
            receipt.identity.clientId == configuration.clientId &&
            receipt.phase in setOf(RemoteSubmissionPhase.Rejected, RemoteSubmissionPhase.Cancelled))
        val result = generativeUiResult("queued-input/cancel", configuration) { c ->
            put("expected_source_store_epoch", expectedSourceStoreEpoch); put("client_id", c.clientId)
            put("conversation_id", receipt.identity.conversationId); put("command_id", receipt.identity.submissionId); put("request_digest", receipt.requestDigest)
        }.jsonObject
        require(result["cancelled"]?.jsonPrimitive?.boolean == true && result["command_id"]?.jsonPrimitive?.content == receipt.identity.submissionId)
    }

    suspend fun readUiSurfaceChanges(identity: UiSurfaceIdentity, baseRevision: Long?, configuration: Config): UiSurfaceUpdate =
        uiJson.decodeFromString(generativeUiResult("changes", configuration) {
            put("identity", uiJson.parseToJsonElement(uiJson.encodeToString(identity)))
            put("base_revision", baseRevision?.let(::JsonPrimitive) ?: JsonNull)
        }.toString())

    suspend fun readUiSurfaceRevision(reference: UiSurfaceRevisionRef, configuration: Config): UiSnapshot? {
        require(reference.revision > 0)
        val result = generativeUiResult("revision", configuration) {
            put("identity", uiJson.parseToJsonElement(uiJson.encodeToString(reference.identity))); put("revision", reference.revision)
        }
        val snapshot = uiJson.decodeFromString<UiSnapshot?>(result.toString())
        require(snapshot == null || snapshot.identity == reference.identity && snapshot.revision == reference.revision &&
            snapshot.phase != UiSurfacePhase.Ready && snapshot.nodes.values.all { it.actions.isEmpty() && it.bindings.isEmpty() })
        return snapshot
    }

    suspend fun previewUiSurface(input: UiPreviewInput, configuration: Config): UiPreview {
        val fields = uiJson.encodeToJsonElement(UiPreviewInput.serializer(), input).jsonObject
        val result = generativeUiResult("preview", configuration) { fields.forEach { (k, v) -> put(k, v) } }
        return uiJson.decodeFromJsonElement(UiPreview.serializer(), result)
    }

    suspend fun submitUiInteraction(input: UiSubmission, configuration: Config): UiRemoteInteractionResult {
        val result = uiJson.decodeFromString<UiRemoteInteractionResult>(
            generativeUiResult("interactions", configuration) { c ->
                put("client_id", c.clientId); put("input", uiJson.parseToJsonElement(uiJson.encodeToString(input)))
            }.toString(),
        )
        require(result.status in setOf("committed", "rejected", "conflict", "unknown"))
        if (result.status == "committed") {
            val receipt = checkNotNull(result.receipt)
            require(receipt.snapshot.identity == input.interaction.identity &&
                receipt.snapshot.revision > input.interaction.expected_surface_revision &&
                // A local click counts from the state as it is now.
                (input.interaction.action?.local == true || receipt.snapshot.revision - input.interaction.expected_surface_revision == 1L) &&
                (receipt.queued_submission_id == null || receipt.queued_submission_id == input.submission_id))
        }
        return result
    }

    /** Freeze pairing, token and TLS pin for the complete transfer. */
    fun journalTransport(configuration: Config? = config): suspend (JsonObject) -> JsonObject = withConfig(configuration) { captured ->
        require(captured.expectedHostId.isNotBlank());
        { request ->
            webHostApi.readAssistantJournal(captured.hostBaseUrl, captured.token, request, captured.pinnedCertificateSha256).also {
                require(it["source_host_id"]?.jsonPrimitive?.content == captured.expectedHostId) { "Assistant journal source mismatch" }
            }
        }
    }

    suspend fun expertRoomReply(command: JsonObject, configuration: Config, expectedStoreEpoch: String?): JsonObject {
        val operation = command["type"]?.jsonPrimitive?.content
        val readOnly = operation in EXPERT_READ_OPS
        require((readOnly || operation in EXPERT_WRITE_OPS) && configuration.expectedHostId.isNotBlank())
        if (expectedStoreEpoch == null) require(readOnly) { "Read the source catalog before changing experts" }
        val response = webHostApi.agentRoomCommand(
            configuration.hostBaseUrl, configuration.token,
            buildJsonObject { put("expected_host_id", configuration.expectedHostId); put("command", command); expectedStoreEpoch?.let { put("expected_source_store_epoch", it) } },
            configuration.pinnedCertificateSha256,
        )
        require(response["host_id"]?.jsonPrimitive?.content == configuration.expectedHostId) { "Expert Room Host changed" }
        val epoch = response["source_store_epoch"]?.jsonPrimitive?.content?.takeIf { it.isNotBlank() }
            ?: error("The Host does not support source-bound expert operations; update or reconnect it")
        require(expectedStoreEpoch == null || epoch == expectedStoreEpoch) { "The expert source Store changed" }
        return response
    }

    suspend fun expertRoomCommand(command: JsonObject, configuration: Config, expectedStoreEpoch: String? = null): JsonElement =
        expertRoomReply(command, configuration, expectedStoreEpoch).getValue("result")

    /** Read only Room history through the captured, encrypted Host connection. */
    suspend fun readExpertHistoryCommand(command: JsonObject, configuration: Config, expectedStoreEpoch: String? = null): JsonObject {
        require(command["type"]?.jsonPrimitive?.content in EXPERT_HISTORY_OPS && configuration.expectedHostId.isNotBlank())
        return expertRoomCommand(command, configuration, expectedStoreEpoch).jsonObject
    }

    fun observationTransport(configuration: Config? = config): suspend (JsonObject) -> JsonObject = withConfig(configuration) { c ->
        require(c.expectedHostId.isNotBlank() && c.clientId.isNotBlank());
        { request -> webHostApi.observeRemoteConversation(c.hostBaseUrl, c.token, request, c.pinnedCertificateSha256) }
    }

    fun resumeTransport(configuration: Config? = config): (RemoteRunKey) -> Flow<SseEvent> = withConfig(configuration) { c ->
        require(c.expectedHostId.isNotBlank() && c.clientId.isNotBlank());
        { key -> webHostApi.resumeRemoteConversation(c.hostBaseUrl, c.token, remoteResumeRequest(c.expectedHostId, c.clientId, key), c.pinnedCertificateSha256) }
    }

    suspend fun fetchHostAgentSettings(configuration: Config, retry: Boolean = false): AgentSettingsResponse? =
        webHostApi.getAgentSettings(configuration.hostBaseUrl, configuration.token, configuration.pinnedCertificateSha256, retry = retry)

    suspend fun submitHostPermissionDecision(payload: Map<String, Any>, configuration: Config? = config) = withConfig(configuration) {
        webHostApi.submitAgentPermissionDecision(it.hostBaseUrl, it.token, payload, it.pinnedCertificateSha256)
    }

    suspend fun parseDocumentAttachment(filename: String, mimeType: String, bytes: ByteArray, configuration: Config? = config): String? {
        val cfg = configuration ?: return null
        if (bytes.isEmpty() || bytes.size > 20 * 1024 * 1024) return null
        return webHostApi.parseDocumentAttachment(
            cfg.hostBaseUrl, cfg.token, filename, mimeType, Base64.encodeToString(bytes, Base64.NO_WRAP), cfg.pinnedCertificateSha256,
        )
    }

    suspend fun cancelAdmittedSubmission(identity: RemoteSubmissionIdentity, configuration: Config? = config): Boolean = withConfig(configuration) { cfg ->
        require(identity.sourceHostId == cfg.expectedHostId && identity.clientId == cfg.clientId)
        webHostApi.cancelAdmittedRemoteSubmission(cfg.hostBaseUrl, cfg.token, identity, cfg.pinnedCertificateSha256)
    }

    suspend fun cancelAgentTask(conversationId: String, parentRunId: String, taskId: String, configuration: Config): JsonObject {
        val intent = buildJsonObject {
            put("hostId", configuration.expectedHostId); put("conversationId", conversationId)
            put("parentRunId", parentRunId); put("taskId", taskId)
        }
        return requestRemoteTaskCancellation(intent) { receiptOnly ->
            webHostApi.taskCancellationCommand(configuration.hostBaseUrl, configuration.token, intent, receiptOnly, configuration.pinnedCertificateSha256)
        }
    }

    suspend fun taskGuidanceCommand(intent: JsonObject, receiptOnly: Boolean, configuration: Config): JsonObject =
        webHostApi.taskGuidanceCommand(configuration.hostBaseUrl, configuration.token, intent, receiptOnly, configuration.pinnedCertificateSha256)

    fun taskProjectionEvents(
        conversationId: String, afterCursor: Long, configuration: Config, expectedSourceStoreEpoch: String?,
    ): Flow<SseEvent> = webHostApi.streamAgentTaskEvents(
        configuration.hostBaseUrl, configuration.token, conversationId, afterCursor, configuration.pinnedCertificateSha256,
        configuration.expectedHostId, expectedSourceStoreEpoch,
    )

    suspend fun submitDeviceToolResult(payload: Map<String, Any>, configuration: Config? = config) = withConfig(configuration) { cfg ->
        require(payload["host_id"] == cfg.expectedHostId && payload["client_id"] == cfg.clientId)
        webHostApi.submitAgentDeviceToolResult(cfg.hostBaseUrl, cfg.token, payload, cfg.pinnedCertificateSha256)
    }

    fun prepareAgentRequest(
        input: ModelInput, conversationId: String? = null, agentMode: Boolean = true,
        responseStyle: String = "casual", customSystemPrompt: String = "", nativeAppHostId: String = "",
        hybridDeviceToolsEnabled: Boolean = false, hybridDeviceCapabilities: Set<String> = emptySet(),
        executionBackend: String? = "nola", submissionId: String,
        currentUserDisplayText: String? = null, configuration: Config? = config,
        expectedConfigurationRevision: Long? = null, expectedParentMessageId: String? = null,
        queuedUserCommandId: String? = null, selectedExperts: JsonArray? = null,
        expertMentions: JsonObject? = null, expertSourceEpoch: String? = null,
        mainAgentDispatch: Boolean = true, uiAction: JsonObject? = null, queuedMessageId: String? = null, replacement: JsonObject? = null,
        replacementResourceIds: List<String>? = null, replacementEpoch: String? = null,
        sourceTools: List<JsonObject> = emptyList(),
    ): JsonObject {
        val cfg = checkNotNull(configuration)
        require(selectedExperts.isNullOrEmpty() || !expertSourceEpoch.isNullOrBlank()) { "Expert directory source is unavailable" }
        require(cfg.expectedHostId.isNotBlank() && cfg.clientId.isNotBlank())
        val deviceBridge = if (hybridDeviceToolsEnabled) deviceBridgeAdvertisement(cfg, conversationId, hybridDeviceCapabilities, input.tools, sourceTools) else null
        val body = buildWebHostAgentRequestBody(
            messages = input.copy(attachments = emptyList()).providerMessages(), conversationId = conversationId, allowLocalDevTools = cfg.allowLocalDevTools,
            maxIterations = cfg.maxIterations, timezone = cfg.timezone, language = cfg.language, agentMode = agentMode,
            responseStyle = responseStyle, customSystemPrompt = customSystemPrompt,
            nativeAppHostId = nativeAppHostId.ifBlank { cfg.nativeAppHostId }, expectedHostId = cfg.expectedHostId, clientId = cfg.clientId,
            deviceBridge = deviceBridge, executionBackend = executionBackend,
            submissionId = submissionId, queuedUserCommandId = queuedUserCommandId, queuedMessageId = queuedMessageId,
        )
        val attachments = input.attachments.coreAttachments()
        return JsonObject(buildMap {
            putAll(MobileCrypto.payloadJsonObject(body))
            if (attachments.isNotEmpty()) put("attachments", attachments)
            put("expected_configuration_revision", expectedConfigurationRevision?.let(::JsonPrimitive) ?: JsonNull)
            put("expected_parent_message_id", expectedParentMessageId?.let(::JsonPrimitive) ?: JsonNull)
            if (mainAgentDispatch) put("expert_dispatch", JsonPrimitive("main_agent"))
            currentUserDisplayText?.let { put("current_user_display_text", JsonPrimitive(it)) }
            expertMentions?.let { put("expert_mentions", it) }
            uiAction?.let { put("ui_action", it) }
            replacement?.let { boundary ->
                require(attachments.isEmpty())
                put("replacement", boundary)
                // An empty list explicitly replaces a text-only question. Never infer it on a failed read.
                put("attachments", JsonArray(checkNotNull(replacementResourceIds).map { id ->
                    buildJsonObject { put("resourceId", id) }
                }))
                replacementEpoch?.let { epoch ->
                    require(expertSourceEpoch == null || epoch == expertSourceEpoch)
                    put("expected_source_store_epoch", JsonPrimitive(epoch))
                }
            }
            selectedExperts?.takeIf { it.isNotEmpty() }?.let {
                put("selected_experts", it); put("expected_source_store_epoch", JsonPrimitive(checkNotNull(expertSourceEpoch)))
            }
        })
    }

    fun streamFrozenSubmission(submission: FrozenRemoteSubmission, configuration: Config? = config): Flow<SseEvent> = withConfig(configuration) { cfg ->
        require(submission.identity.sourceHostId == cfg.expectedHostId && submission.identity.clientId == cfg.clientId)
        webHostApi.streamBoundAgentRequest(cfg.hostBaseUrl, cfg.token, submission, cfg.pinnedCertificateSha256)
    }

    fun submissionTransport(configuration: Config? = config): suspend (JsonObject) -> JsonObject = withConfig(configuration) { cfg ->
        { request ->
            webHostApi.remoteSubmission(cfg.hostBaseUrl, cfg.token, request, cfg.pinnedCertificateSha256).also {
                require(it["source_host_id"]?.jsonPrimitive?.content == cfg.expectedHostId)
            }
        }
    }

    internal var deviceToolResolver = WebAgentDeviceToolResolver { allowedCapabilities, identity, authorized, permissionMode ->
        AgentCoreToolCatalog.hybridAdvertisementTools(allowedCapabilities, identity, authorized, permissionMode)
    }

    fun contextToolSchemas(
        conversationId: String?, hybridDeviceToolsEnabled: Boolean, hybridDeviceCapabilities: Set<String>,
        permissionMode: AndroidAgentPermissionMode = AndroidAgentPermissionMode.WorkspaceAuto, configuration: Config? = config,
    ): List<JsonElement> {
        val cfg = configuration?.takeIf { hybridDeviceToolsEnabled && it.expectedHostId.isNotBlank() && it.clientId.isNotBlank() } ?: return emptyList()
        if (conversationId.isNullOrBlank()) return emptyList()
        return deviceToolResolver.resolve(hybridDeviceCapabilities, AgentCoreRuntimeIdentity(cfg.expectedHostId, cfg.clientId, conversationId), true, permissionMode)
    }

    internal fun deviceBridgeAdvertisement(
        config: Config, sessionId: String?, allowedCapabilities: Set<String>, preparedTools: List<JsonElement>,
        sourceTools: List<JsonObject> = emptyList(),
    ): JsonObject? {
        if (config.expectedHostId.isBlank() || config.clientId.isBlank() || sessionId.isNullOrBlank()) return null
        val useSources = AndroidConversationDataTools.CAPABILITY in allowedCapabilities
        val tools = buildList {
            // Keep Core's flat descriptors intact, including source groups and future fields.
            if (useSources) for (schema in sourceTools) {
                require(schema["capability"] == JsonPrimitive(AndroidConversationDataTools.CAPABILITY) &&
                    schema["platform"] == JsonPrimitive("android") && schema["read_only"] == JsonPrimitive(true) &&
                    schema.getValue("name").jsonPrimitive.content in AndroidConversationDataTools.names)
                add(JsonObject(schema + ("allow_result_egress" to JsonPrimitive(true))))
            }
            for (schema in preparedTools) {
                val root = schema as? JsonObject ?: continue
                val metadata = root["x_nola"] as? JsonObject ?: continue
                if (metadata["target"] != JsonPrimitive("device")) continue
                val capability = metadata["capability"]?.jsonPrimitive?.content ?: continue
                if (capability !in allowedCapabilities || capability == AndroidConversationDataTools.CAPABILITY) continue
                val name = root["function"]?.jsonObject?.get("name")?.jsonPrimitive?.content ?: continue
                // Once source sharing is enabled, disabling the calendar source must not
                // bring back the old calendar read. Calendar writes remain independent.
                if (name in AndroidConversationDataTools.names &&
                    (useSources || name != AndroidConversationDataTools.LEGACY_CALENDAR || capability != "calendar")) continue
                add(buildJsonObject { put("schema", root); put("capability", capability); put("allow_result_egress", true) })
            }
        }
        if (tools.isEmpty()) return null
        return buildJsonObject {
            put("protocol_version", 1); put("host_id", config.expectedHostId); put("client_id", config.clientId)
            put("session_id", sessionId); put("allow_result_egress", true); put("tools", JsonArray(tools))
        }
    }

    override suspend fun generateSummary(input: ModelInput, timeout: Duration?): ModelOutput {
        val collectSummary: suspend () -> ModelOutput = {
            summaryHost?.let { host ->
                val messages = input.canonicalMessages
                require(messages.isNotEmpty())
                val result = host.invoke(UUID.randomUUID().toString(), "context_summary",
                    buildJsonObject { put("messages", JsonArray(messages)) }, timeout?.inWholeMilliseconds ?: 60_000)
                ModelOutput(result.getValue("content").jsonPrimitive.content)
            } ?: ModelOutput(buildString { generateSummaryStream(input).collect(::append) }.trim())
        }
        return if (timeout != null) withTimeout(timeout) { collectSummary() } else collectSummary()
    }

    suspend fun v2ChatHistory(
        localId: String, remoteId: String, cfg: Config, checkExists: Boolean, shown: com.nola.data.remote.api.WebHostChatHistory? = null,
    ) = webHostApi.v2ChatHistory(cfg, localId, remoteId, checkExists, shown)

    internal suspend fun hostHistoryTitle(cfg: Config, id: String) = webHostApi.hostHistoryTitle(cfg, id)

    suspend fun v2CreateConversation(
        title: String = "Chat", configuration: Config? = config, permission: AndroidAgentPermissionMode? = null,
    ): String = withConfig(configuration) {
        webHostApi.v2CreateConversation(it.hostBaseUrl, it.token, title, it.pinnedCertificateSha256, permission)
    }
    suspend fun cancelV2Conversation(conversationId: String, configuration: Config? = config): Boolean =
        withConfig(configuration) { webHostApi.v2CancelConversation(it.hostBaseUrl, it.token, conversationId, it.pinnedCertificateSha256) }
    suspend fun v2CancelConversation(conversationId: String, configuration: Config? = config): Boolean = cancelV2Conversation(conversationId, configuration)
    suspend fun v2DeleteConversation(conversationId: String, configuration: Config? = config) =
        withConfig(configuration) { webHostApi.v2DeleteConversation(it.hostBaseUrl, it.token, conversationId, it.pinnedCertificateSha256) }
    suspend fun v2CompactConversation(conversationId: String, configuration: Config? = config): JsonObject =
        withConfig(configuration) { webHostApi.v2CompactConversation(it.hostBaseUrl, it.token, conversationId, it.pinnedCertificateSha256) }
    suspend fun v2BranchConversation(conversationId: String, configuration: Config? = config): JsonObject =
        withConfig(configuration) { webHostApi.v2BranchConversation(it.hostBaseUrl, it.token, conversationId, it.pinnedCertificateSha256) }
    suspend fun v2WorkspaceReview(conversationId: String, configuration: Config? = config): JsonObject =
        withConfig(configuration) { webHostApi.v2WorkspaceReview(it.hostBaseUrl, it.token, conversationId, it.pinnedCertificateSha256) }
    suspend fun listWorkspaceDirectories(path: String? = null, configuration: Config? = config): HostWorkspaceDirectoryListing =
        withConfig(configuration) { webHostApi.listWorkspaceDirectories(it.hostBaseUrl, it.token, path, it.pinnedCertificateSha256) }
    suspend fun updateConversationWorkspace(conversationId: String, workspaceRoot: String, configuration: Config? = config): Pair<String, Boolean> =
        withConfig(configuration) {
            webHostApi.updateConversationWorkspace(it.hostBaseUrl, it.token, conversationId, workspaceRoot,
                it.pinnedCertificateSha256, expectedHostId = it.expectedHostId)
        }
    internal suspend fun workerAccess(config: Config, retry: Boolean): List<WorkerAccess> =
        webHostApi.workerAccess(config.hostBaseUrl, config.token, config.pinnedCertificateSha256, retry = retry)

    internal suspend fun issueWorkerCode(config: Config, target: WorkerTarget): WorkerInvitation =
        webHostApi.issueWorkerCode(config.hostBaseUrl, config.token, config.pinnedCertificateSha256, target)

    internal suspend fun revokeWorker(config: Config, record: WorkerAccess) =
        webHostApi.revokeWorker(config.hostBaseUrl, config.token, config.pinnedCertificateSha256, record)

    internal suspend fun verifyNodes(config: Config, retry: Boolean): VerifyNodes =
        webHostApi.verifyNodes(config.hostBaseUrl, config.token, config.pinnedCertificateSha256, retry = retry)

    internal suspend fun verifyRuns(config: Config, owner: String, retry: Boolean): List<VerifyRunSummary> =
        webHostApi.verifyRuns(config.hostBaseUrl, config.token, config.pinnedCertificateSha256, owner, retry = retry)

    internal suspend fun conversationProject(config: Config, owner: String): HostConversationProject =
        webHostApi.conversationProject(config.hostBaseUrl, config.token, config.pinnedCertificateSha256, owner)

    internal suspend fun dispatchWorkerTask(config: Config, owner: String, task: WorkerTask): VerifyRunSummary =
        webHostApi.dispatchWorkerTask(config.hostBaseUrl, config.token, config.pinnedCertificateSha256, owner, task)

    internal suspend fun cancelVerifyRun(config: Config, owner: String, run: VerifyRun) =
        webHostApi.cancelVerifyRun(config.hostBaseUrl, config.token, config.pinnedCertificateSha256, owner, run)

    internal suspend fun verifyDecision(config: Config, owner: String, run: VerifyRun, action: VerifyDecision) =
        webHostApi.verifyDecision(config.hostBaseUrl, config.token, config.pinnedCertificateSha256, owner, run, action)

    suspend fun botContext(id: String, configuration: Config) =
        webHostApi.botContext(configuration.hostBaseUrl, configuration.token, id, configuration.pinnedCertificateSha256)

    suspend fun executeSlashCommand(conversationId: String?, input: String, locale: String, configuration: Config) =
        webHostApi.executeSlashCommand(configuration.hostBaseUrl, configuration.token, conversationId, input, locale,
            configuration.pinnedCertificateSha256)

    suspend fun mutateQueue(
        conversationId: String, action: com.nola.data.remote.api.WebHostApiService.QueueAction,
        value: String, configuration: Config, expectedRunId: String? = null, hostSendsWith: String? = null,
    ) = webHostApi.mutateQueue(configuration.hostBaseUrl, configuration.token, conversationId, action,
        value, configuration.pinnedCertificateSha256, expectedRunId, hostSendsWith)

    suspend fun conversationPermissionMode(conversationId: String, configuration: Config): AndroidAgentPermissionMode =
        withConfig(configuration) { webHostApi.conversationPermissionMode(it.hostBaseUrl, it.token, conversationId, it.pinnedCertificateSha256) }

    suspend fun getConversationRuntimeSnapshot(conversationId: String, configuration: Config? = config): ConversationRuntimeSnapshot =
        withConfig(configuration) { webHostApi.getConversationRuntimeSnapshot(it.hostBaseUrl, it.token, conversationId, it.pinnedCertificateSha256) }
    suspend fun patchConversationRuntimeState(conversationId: String, patch: ConversationControlPatch, configuration: Config? = config): ConversationRuntimeSnapshot =
        withConfig(configuration) { webHostApi.patchConversationRuntimeState(it.hostBaseUrl, it.token, conversationId, patch, it.pinnedCertificateSha256) }
    suspend fun updateConversationModelOverride(conversationId: String, modelOverride: String?, configuration: Config? = config): ConversationRuntimeSnapshot =
        withConfig(configuration) { webHostApi.updateConversationModelOverride(it.hostBaseUrl, it.token, conversationId, modelOverride, it.pinnedCertificateSha256) }
    suspend fun getExecutionBackendsUsage(backendId: String? = null, refresh: Boolean = false, configuration: Config? = config): List<ExecutionBackendUsageDto> =
        withConfig(configuration) { webHostApi.getExecutionBackendsUsage(it.hostBaseUrl, it.token, backendId, refresh, it.pinnedCertificateSha256) }
    suspend fun v2RespondPermission(conversationId: String, requestId: String, allow: Boolean, scope: String = "once", configuration: Config? = config): JsonObject =
        withConfig(configuration) { webHostApi.v2RespondPermission(it.hostBaseUrl, it.token, conversationId, requestId, allow, scope, it.pinnedCertificateSha256) }
    suspend fun v2RespondUserInput(conversationId: String, requestId: String, answer: String?, configuration: Config? = config): JsonObject =
        withConfig(configuration) { webHostApi.v2RespondUserInput(it.hostBaseUrl, it.token, conversationId, requestId, answer, it.pinnedCertificateSha256) }
    suspend fun v2SubmitUiInteraction(conversationId: String, interaction: JsonObject, configuration: Config? = config): JsonObject =
        withConfig(configuration) { webHostApi.v2SubmitUiInteraction(it.hostBaseUrl, it.token, conversationId, interaction, it.pinnedCertificateSha256) }

    override fun generateSummaryStream(input: ModelInput): Flow<String> = flow {
        val cfg = checkNotNull(config) { "Web Agent Host is not configured" }.copy()
        val prompt = input.messages.lastOrNull()?.get("content")?.toString().orEmpty()
        val conversationId = webHostApi.v2CreateConversation(cfg.hostBaseUrl, cfg.token, "Summary", cfg.pinnedCertificateSha256)
        try {
            var emittedAny = false
            webHostApi.v2StreamMessage(cfg.hostBaseUrl, cfg.token, conversationId, prompt, cfg.pinnedCertificateSha256,
                attachments = input.attachments.coreAttachments()).collect { event ->
                when (event) {
                    is SseEvent.V2TextDelta -> if (event.delta.isNotEmpty()) { emittedAny = true; emit(event.delta) }
                    is SseEvent.V2TurnCompleted -> if (!emittedAny && event.finalText.isNotEmpty()) { emittedAny = true; emit(event.finalText) }
                    is SseEvent.Error -> error(redactHostToolText(event.message))
                    else -> Unit
                }
            }
        } finally {
            runCatching { webHostApi.v2DeleteConversation(cfg.hostBaseUrl, cfg.token, conversationId, cfg.pinnedCertificateSha256) }
        }
    }

    override suspend fun chat(message: String, systemPrompt: String?, enableThinking: Boolean, timeout: Duration?): String =
        generateSummary(ModelInput(listOf(mapOf("role" to "user", "content" to message)), systemPrompt = systemPrompt, userPrefs = mapOf("enable_thinking" to enableThinking.toString())), timeout).text
}

internal class HostConversationPins(
    private val api: WebHostApiService,
    private val config: WebAgentProvider.Config,
) {
    data class Pin(val shelf: ConversationShelf, val revision: Long)

    private suspend fun request(id: String, fields: JsonObject): JsonObject {
        require(config.expectedHostId.isNotBlank() && CONVERSATION_ID_REGEX.matches(id))
        val response = api.permissionConfiguration(config.hostBaseUrl, config.token, buildJsonObject {
            put("expected_host_id", config.expectedHostId); put("conversation_id", id); put("client_id", config.clientId)
            fields.forEach { (k, v) -> put(k, v) }
        }, config.pinnedCertificateSha256)
        require(response["source_host_id"]?.jsonPrimitive?.content == config.expectedHostId)
        return response.getValue("result").jsonObject
    }

    suspend fun read(ids: List<String>): Map<String, Pin> = buildMap {
        for (page in ids.chunked(256)) {
            val response = request(page.first(), buildJsonObject {
                put("operation", "read"); put("pin_ids", JsonArray(page.map(::JsonPrimitive)))
            })
            for ((id, value) in response.getValue("pins").jsonObject) {
                require(id in page)
                val fields = value.jsonObject
                val revision = fields.getValue("configurationRevision").jsonPrimitive.content.toLong()
                require(revision > 0)
                fields.getValue("isPinned").jsonPrimitive.boolean
                put(id, Pin(ConversationShelf.read(fields, 0L), revision))
            }
        }
    }

    suspend fun set(id: String, expectedRevision: Long, change: ConversationShelf.Change) {
        val result = request(id, buildJsonObject {
            put("operation", "patch"); put("expected_revision", expectedRevision); put(change.field, change.on)
        })
        require(result.getValue("conversation_id").jsonPrimitive.content == id &&
            result.getValue(change.field).jsonPrimitive.boolean == change.on &&
            result.getValue("configurationRevision").jsonPrimitive.content.toLong() == expectedRevision + 1)
    }
}

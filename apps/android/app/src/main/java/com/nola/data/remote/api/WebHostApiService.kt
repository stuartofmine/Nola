package com.nola.data.remote.api

import com.nola.core.NolaJson
import com.nola.core.AndroidAgentPermissionMode
import com.nola.core.CanonicalError
import com.nola.core.CanonicalErrorParser
import com.nola.data.local.ConversationControlPatch
import com.nola.data.local.ConversationRuntimeSnapshot
import com.nola.data.local.ConversationRuntimeSnapshotDecoder
import com.nola.data.remote.dto.AgentSettingsResponse
import com.nola.data.remote.dto.ExecutionBackendUsageDto
import com.nola.data.remote.dto.ExecutionBackendsUsageResponseDto
import com.nola.data.remote.dto.VerifiedHostTransport
import com.nola.data.remote.mobile_crypto.EncryptedEnvelope
import com.nola.data.remote.mobile_crypto.MobileCrypto
import com.nola.data.remote.sse.SseClient
import com.nola.data.remote.sse.SseEvent
import io.ktor.client.HttpClient
import io.ktor.client.call.body
import io.ktor.client.request.header
import io.ktor.client.request.preparePost
import io.ktor.client.request.request
import io.ktor.client.request.setBody
import io.ktor.client.statement.bodyAsChannel
import io.ktor.http.ContentType
import io.ktor.http.HttpMethod
import io.ktor.http.content.TextContent
import io.ktor.utils.io.core.readBytes
import io.ktor.utils.io.readRemaining
import kotlinx.coroutines.flow.Flow
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.net.URI
import java.net.URLEncoder
import java.security.MessageDigest
import java.util.Base64
import java.util.UUID
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import javax.inject.Inject
import javax.inject.Singleton

internal val GENERATIVE_UI_OPERATIONS: Set<String> = setOf(
    "surfaces",
    "interactions",
    "queued-input",
    "queued-input/cancel",
    "revision",
    "changes",
    "preview",
)

@Singleton
class WebHostApiService @Inject constructor(
    private val httpClient: HttpClient,
    private val sseClient: SseClient,
    private val httpClientFactory: WebHostHttpClientFactory
) {
    private val json = NolaJson.Wire

    private fun decryptEnvelope(text: String, token: String): JsonObject? =
        if (token.isBlank()) null else runCatching {
            MobileCrypto.decryptJsonObject(json.decodeFromString<EncryptedEnvelope>(text), token)
        }.getOrNull()

    private fun decryptOrParseJsonObject(text: String, token: String): JsonObject =
        decryptEnvelope(text, token)
            ?: runCatching { json.parseToJsonElement(text) as? JsonObject }.getOrNull()
            ?: JsonObject(emptyMap())

    private fun decryptErrorText(text: String, token: String): String =
        decryptEnvelope(text, token)?.toString() ?: text

    private suspend fun requestV2Json(
        method: HttpMethod,
        hostBaseUrl: String,
        token: String,
        path: String,
        body: JsonObject? = null,
        pinnedCertificateSha256: String = "",
        client: HttpClient = httpClientFactory.controlClientFor(hostBaseUrl, pinnedCertificateSha256),
        onRoute: ((VerifiedHostTransport) -> Unit)? = null,
        allowNotFound: Boolean = false,
    ): JsonObject {
        val url = webHostV2ApiUrl(hostBaseUrl, path)
        val useMobileCrypto = token.isNotBlank()
        val bodyText = body?.let {
            if (useMobileCrypto) json.encodeToString(MobileCrypto.encryptJsonObject(it, token)) else it.toString()
        }
        val response = client.request(url) {
            this.method = method
            header("X-Nola-Client", "android")
            header("Accept", "application/json")
            if (useMobileCrypto) {
                mobileAuthHeaders(token, method.value, url, body = bodyText.orEmpty()).forEach { (k, v) -> header(k, v) }
                if (method != HttpMethod.Delete) header("X-Nola-Mobile-Crypto", "aes-gcm-v1")
            }
            if (bodyText != null) setBody(TextContent(bodyText, ContentType.Application.Json))
        }
        val route = if (onRoute == null) null else when {
            response.call.request.attributes.getOrNull(tailcatRoutedRequest) == true -> VerifiedHostTransport.Tailcat
            hostBaseUrl.startsWith("http://", ignoreCase = true) && !httpClientFactory.tailcatAvailable ->
                VerifiedHostTransport.DirectWithoutTailcat
            else -> VerifiedHostTransport.Direct
        }
        val status = response.status.value
        if (allowNotFound && status == 404) return JsonObject(emptyMap())
        val text = if (method == HttpMethod.Delete && status in 200..299) "" else response.body<String>()
        if (status !in 200..299) {
            if (method == HttpMethod.Delete) error("WebHost v2 DELETE $path failed ($status)")
            val decryptedBody = decryptErrorText(text, token)
            val canonicalError = CanonicalErrorParser.parseFromJson(decryptedBody, status)
            if (onRoute != null || canonicalError != null) {
                throw WebHostStatusException(
                    statusCode = status,
                    errorCode = canonicalError?.code,
                    verificationRoute = route,
                    canonicalError = canonicalError,
                )
            }
            val label = if (method == HttpMethod.Post) "rejected $path" else "${method.value} $path failed"
            error("WebHost v2 $label ($status): $decryptedBody")
        }
        route?.let { onRoute?.invoke(it) }
        return if (text.isEmpty()) JsonObject(emptyMap()) else decryptOrParseJsonObject(text, token)
    }

    private suspend fun postV2Json(
        hostBaseUrl: String, token: String, path: String, body: JsonObject, pinnedCertificateSha256: String,
    ): JsonObject = requestV2Json(HttpMethod.Post, hostBaseUrl, token, path, body, pinnedCertificateSha256)

    private suspend fun patchV2Json(
        hostBaseUrl: String, token: String, path: String, body: JsonObject, pinnedCertificateSha256: String,
    ): JsonObject = requestV2Json(HttpMethod.Patch, hostBaseUrl, token, path, body, pinnedCertificateSha256)

    private suspend fun getV2Json(
        hostBaseUrl: String,
        token: String,
        path: String,
        pinnedCertificateSha256: String,
        client: HttpClient = httpClientFactory.controlClientFor(hostBaseUrl, pinnedCertificateSha256),
        onRoute: ((VerifiedHostTransport) -> Unit)? = null,
    ): JsonObject = requestV2Json(HttpMethod.Get, hostBaseUrl, token, path, null, pinnedCertificateSha256, client, onRoute)

    suspend fun v2CreateConversation(
        hostBaseUrl: String, token: String, title: String = "", pinnedCertificateSha256: String = "",
    ): String {
        val created = postV2Json(hostBaseUrl, token, "chat/conversations", buildJsonObject { put("title", title) }, pinnedCertificateSha256)
        return created.nonBlankString("conversationId") ?: error("WebHost v2 returned no conversationId")
    }

    suspend fun v2ChatHistory(
        hostBaseUrl: String, token: String, localId: String, remoteId: String, expectedHostId: String,
        pinnedCertificateSha256: String, checkExists: Boolean,
    ): WebHostChatHistory? {
        val path = "chat/conversations/" + URLEncoder.encode(remoteId, "UTF-8")
        if (checkExists) {
            try {
                getV2Json(hostBaseUrl, token, "$path/configuration", pinnedCertificateSha256, onRoute = {})
            } catch (failure: WebHostStatusException) {
                if (failure.statusCode == 404) return null
                throw failure
            }
        }
        val progress = getV2Json(hostBaseUrl, token, "$path/progress", pinnedCertificateSha256)
        val body = buildJsonObject { put("operation", "history"); put("expected_host_id", expectedHostId) }
        val history = postV2Json(hostBaseUrl, token, "$path/messages", body, pinnedCertificateSha256)
        return decodeWebHostChatHistory(localId, remoteId, expectedHostId, progress, history)
    }

    suspend fun v2DeleteConversation(
        hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = "",
    ) {
        requestV2Json(
            HttpMethod.Delete, hostBaseUrl, token, "chat/conversations/$conversationId",
            pinnedCertificateSha256 = pinnedCertificateSha256, allowNotFound = true,
        )
    }

    private fun streamV2(
        hostBaseUrl: String,
        token: String,
        path: String,
        payload: JsonObject? = null,
        accept: String = "text/event-stream",
        extraHeaders: Map<String, String> = emptyMap(),
        pinnedCertificateSha256: String = "",
    ): Flow<SseEvent> {
        val url = webHostV2ApiUrl(hostBaseUrl, path)
        val useMobileCrypto = token.isNotBlank()
        val wireBodyJson = payload?.let {
            if (useMobileCrypto) json.encodeToString(MobileCrypto.encryptJsonObject(it, token)) else it.toString()
        }
        val method = if (wireBodyJson != null) "POST" else "GET"
        val headers = buildMap {
            put("X-Nola-Client", "android")
            if (wireBodyJson != null) put("Content-Type", "application/json")
            put("Accept", accept)
            putAll(extraHeaders)
            if (useMobileCrypto) {
                putAll(mobileAuthHeaders(token, method, url, body = wireBodyJson.orEmpty()))
                put("X-Nola-Mobile-Crypto", "aes-gcm-v1")
            }
        }
        val client = httpClientFactory.clientFor(hostBaseUrl, pinnedCertificateSha256)
        val cryptoToken = token.takeIf { useMobileCrypto }
        return if (wireBodyJson != null) {
            sseClient.stream(url, wireBodyJson, headers, cryptoToken, client)
        } else {
            sseClient.streamGet(url, headers, cryptoToken, client)
        }
    }

    private fun streamV2Payload(
        hostBaseUrl: String, token: String, conversationId: String, payload: JsonObject, pinnedCertificateSha256: String,
    ): Flow<SseEvent> = streamV2(
        hostBaseUrl = hostBaseUrl,
        token = token,
        path = "chat/conversations/$conversationId/messages",
        payload = payload,
        extraHeaders = mapOf("Accept-Language" to java.util.Locale.getDefault().toLanguageTag()),
        pinnedCertificateSha256 = pinnedCertificateSha256,
    )

    fun v2StreamMessage(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        content: String,
        pinnedCertificateSha256: String = "",
        attachments: kotlinx.serialization.json.JsonArray? = null,
        modelId: String? = null,
        reasoningEffort: String? = null,
        permissionProfile: String? = null,
        selectedExperts: kotlinx.serialization.json.JsonArray? = null,
        deviceBridge: JsonObject? = null,
    ): Flow<SseEvent> {
        val payload = buildJsonObject {
            put("expert_dispatch", "main_agent")
            put("content", content)
            if (attachments != null && attachments.isNotEmpty()) put("attachments", attachments)
            if (!modelId.isNullOrBlank()) put("modelId", modelId)
            if (!reasoningEffort.isNullOrBlank()) put("reasoningEffort", reasoningEffort)
            if (!permissionProfile.isNullOrBlank()) put("permissionProfile", permissionProfile)
            if (selectedExperts != null && selectedExperts.isNotEmpty()) put("selected_experts", selectedExperts)
            if (deviceBridge != null) put("device_bridge", deviceBridge)
        }
        return streamV2Payload(hostBaseUrl, token, conversationId, payload, pinnedCertificateSha256)
    }

    suspend fun v2CancelConversation(
        hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = "",
    ) {
        postV2Json(hostBaseUrl, token, "chat/conversations/$conversationId/cancel", JsonObject(emptyMap()), pinnedCertificateSha256)
    }

    suspend fun parseDocumentAttachment(
        hostBaseUrl: String, token: String, filename: String, mimeType: String, base64Data: String, pinnedCertificateSha256: String = "",
    ): String? {
        val response = postV2Json(
            hostBaseUrl, token, "attachments/parse",
            buildJsonObject { put("filename", filename); put("mime_type", mimeType); put("data_base64", base64Data) },
            pinnedCertificateSha256,
        )
        if (response["extracted"]?.jsonPrimitive?.booleanOrNull == false) return null
        return response["text"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf { it.isNotEmpty() }
    }

    suspend fun v2RespondPermission(
        hostBaseUrl: String, token: String, conversationId: String, requestId: String, allow: Boolean, scope: String = "once", pinnedCertificateSha256: String = "",
    ): JsonObject = postV2Json(
        hostBaseUrl, token, "chat/conversations/$conversationId/permission",
        buildJsonObject { put("request_id", requestId); put("allow", allow); put("scope", scope) }, pinnedCertificateSha256,
    )

    suspend fun v2RespondUserInput(
        hostBaseUrl: String, token: String, conversationId: String, requestId: String, answer: String?, pinnedCertificateSha256: String = "",
    ): JsonObject = postV2Json(
        hostBaseUrl, token, "chat/conversations/$conversationId/user-input",
        buildJsonObject { put("request_id", requestId); if (answer != null) put("answer", answer) }, pinnedCertificateSha256,
    )

    suspend fun v2SubmitUiInteraction(
        hostBaseUrl: String, token: String, conversationId: String, interaction: JsonObject, pinnedCertificateSha256: String = "",
    ): JsonObject = postV2Json(hostBaseUrl, token, "chat/conversations/$conversationId/ui-interactions", interaction, pinnedCertificateSha256)

    suspend fun v2TruncateConversation(
        hostBaseUrl: String, token: String, conversationId: String, fromSeq: Long, pinnedCertificateSha256: String = "",
    ): JsonObject = postV2Json(hostBaseUrl, token, "chat/conversations/$conversationId/truncate", buildJsonObject { put("fromSeq", fromSeq) }, pinnedCertificateSha256)

    suspend fun v2CompactConversation(
        hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = "",
    ): JsonObject = postV2Json(hostBaseUrl, token, "chat/conversations/$conversationId/compact", JsonObject(emptyMap()), pinnedCertificateSha256)

    suspend fun v2BranchConversation(
        hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = "",
    ): JsonObject = postV2Json(hostBaseUrl, token, "chat/conversations/$conversationId/branch", JsonObject(emptyMap()), pinnedCertificateSha256)

    suspend fun v2WorkspaceReview(
        hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = "",
    ): JsonObject = getV2Json(hostBaseUrl, token, "chat/conversations/$conversationId/workspace-review", pinnedCertificateSha256)

    suspend fun listWorkspaceDirectories(
        hostBaseUrl: String, token: String, path: String? = null, pinnedCertificateSha256: String = "",
    ): HostWorkspaceDirectoryListing {
        val queryPath = if (path.isNullOrBlank()) "workspace/directories"
        else "workspace/directories?path=${URLEncoder.encode(path, Charsets.UTF_8.name())}"
        return parseHostWorkspaceDirectoryListing(getV2Json(hostBaseUrl, token, queryPath, pinnedCertificateSha256))
    }

    suspend fun updateConversationWorkspace(
        hostBaseUrl: String, token: String, conversationId: String, workspaceRoot: String, pinnedCertificateSha256: String = "",
    ): Pair<String, Boolean> {
        val body = patchV2Json(
            hostBaseUrl, token, "chat/conversations/$conversationId/workspace",
            buildJsonObject { put("workspace_root", workspaceRoot) }, pinnedCertificateSha256,
        )
        val resolvedRoot = body.nonBlankString("workspace_root") ?: workspaceRoot
        return resolvedRoot to (body["is_scratch_workspace"]?.jsonPrimitive?.booleanOrNull ?: false)
    }

    suspend fun getConversationRuntimeSnapshot(
        hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = "",
    ): ConversationRuntimeSnapshot = ConversationRuntimeSnapshotDecoder.decode(
        conversationId,
        getV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/runtime-snapshot", pinnedCertificateSha256),
    )

    suspend fun patchConversationRuntimeState(
        hostBaseUrl: String, token: String, conversationId: String, patch: ConversationControlPatch, pinnedCertificateSha256: String = "",
    ): ConversationRuntimeSnapshot = ConversationRuntimeSnapshotDecoder.decode(
        conversationId,
        patchV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/runtime-state", patch.toJsonObject(), pinnedCertificateSha256),
    )

    suspend fun updateConversationModelOverride(
        hostBaseUrl: String, token: String, conversationId: String, modelOverride: String?, pinnedCertificateSha256: String = "",
    ): ConversationRuntimeSnapshot {
        val normalized = modelOverride?.trim()?.takeIf { it.isNotEmpty() }
        val patch = if (normalized != null) ConversationControlPatch(modelOverride = normalized)
        else ConversationControlPatch(clearModelOverride = true)
        return patchConversationRuntimeState(hostBaseUrl, token, conversationId, patch, pinnedCertificateSha256)
    }

    suspend fun getExecutionBackendsUsage(
        hostBaseUrl: String, token: String, backendId: String? = null, refresh: Boolean = false, pinnedCertificateSha256: String = "",
    ): List<ExecutionBackendUsageDto> {
        val params = buildList {
            backendId?.trim()?.takeIf { it.isNotEmpty() }?.let { add("backend_id=${encodeUrlSegment(it)}") }
            if (refresh) add("refresh=true")
        }
        val path = if (params.isEmpty()) "execution-backends/usage" else "execution-backends/usage?${params.joinToString("&")}"
        val body = getV2Json(hostBaseUrl, token, path, pinnedCertificateSha256)
        return NolaJson.Lenient.decodeFromJsonElement(ExecutionBackendsUsageResponseDto.serializer(), body).backends
    }

    private suspend inline fun runGitHubSkillRequest(
        fallbackMessage: String,
        block: () -> JsonObject,
    ): JsonObject {
        val body = try {
            block()
        } catch (cancel: kotlinx.coroutines.CancellationException) {
            throw cancel
        } catch (error: Exception) {
            val detail = (error as? WebHostStatusException)?.canonicalError?.userMessage?.takeIf { it.isNotBlank() }
                ?: extractGitHubSkillErrorMessage(error.message)
                ?: error.localizedMessage
                ?: fallbackMessage
            throw IllegalStateException(detail, error)
        }
        if (body["ok"]?.jsonPrimitive?.booleanOrNull == false) {
            val detail = body["message"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
                ?: body["error"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
                ?: fallbackMessage
            throw IllegalStateException(detail)
        }
        return body
    }

    suspend fun searchGitHubSkills(
        hostBaseUrl: String,
        token: String,
        query: String,
        limit: Int = 10,
        pinnedCertificateSha256: String = "",
    ): List<GitHubSkillSearchItem> {
        val encodedQuery = java.net.URLEncoder.encode(query.trim(), Charsets.UTF_8.name())
        val clampedLimit = limit.coerceIn(1, 30)
        val body = runGitHubSkillRequest("GitHub skill search failed") {
            getV2Json(
                hostBaseUrl = hostBaseUrl,
                token = token,
                path = "skills/github/search?q=$encodedQuery&limit=$clampedLimit",
                pinnedCertificateSha256 = pinnedCertificateSha256,
            )
        }
        return parseGitHubSkillSearchResults(body)
    }

    suspend fun installGitHubSkill(
        hostBaseUrl: String,
        token: String,
        source: String,
        skillPath: String? = null,
        pinnedCertificateSha256: String = "",
    ): GitHubSkillInstallResult {
        val normalizedPath = skillPath?.trim()?.takeIf { it.isNotEmpty() }
        val requestBody = buildJsonObject {
            put("source", source.trim())
            if (normalizedPath != null) {
                put("skill_path", normalizedPath)
            }
        }
        val body = runGitHubSkillRequest("GitHub skill install failed") {
            postV2Json(
                hostBaseUrl = hostBaseUrl,
                token = token,
                path = "skills/github/install",
                body = requestBody,
                pinnedCertificateSha256 = pinnedCertificateSha256,
            )
        }
        return parseGitHubSkillInstallResult(body)
    }

    suspend fun expertMessageCommand(hostBaseUrl: String, token: String, operation: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        require(operation in setOf("parent", "admit", "manifest"))
        val payload = buildJsonObject {
            request.forEach { (k, v) -> put(k, v) }
            put("operation", operation)
            if (!request.containsKey("type")) {
                put("type", operation)
            }
        }
        return postV2Json(hostBaseUrl, token, "agent-rooms", payload, pinnedCertificateSha256)
    }

    private fun extractConversationId(request: JsonObject): String {
        val identity = request["identity"] as? JsonObject
        return request.nonBlankString("conversation_id", "conversationId")
            ?: identity?.nonBlankString("conversation_id")
            ?: (identity?.get("owner") as? JsonObject)?.nonBlankString("conversation_id")
            ?: listOf("at", "through", "after", "seal").firstNotNullOfOrNull { key ->
                ((request[key] as? JsonObject)?.get("identity") as? JsonObject)?.nonBlankString("conversation_id")
            }
            ?: (((request["snapshot"] as? JsonObject)?.get("at") as? JsonObject)?.get("identity") as? JsonObject)
                ?.nonBlankString("conversation_id")
            ?: ((((request["input"] as? JsonObject)?.get("interaction") as? JsonObject)
                ?.get("identity") as? JsonObject)?.get("owner") as? JsonObject)
                ?.nonBlankString("conversation_id")
            ?: ""
    }

    suspend fun goalControl(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        val convId = extractConversationId(request)
        return postV2Json(hostBaseUrl, token, "chat/conversations/$convId/goal", request, pinnedCertificateSha256)
    }

    suspend fun conversationProgress(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        val convId = extractConversationId(request)
        val expectedHostId = (request["expected_host_id"] as? JsonPrimitive)?.takeIf { it.isString }?.content?.takeIf { it.isNotBlank() }
        val queryParts = buildList {
            if (expectedHostId != null) {
                add("expected_host_id=${java.net.URLEncoder.encode(expectedHostId, "UTF-8")}")
            }
            if (convId.isNotBlank()) {
                add("conversation_id=${java.net.URLEncoder.encode(convId, "UTF-8")}")
            }
        }
        val querySuffix = if (queryParts.isEmpty()) "" else "?${queryParts.joinToString("&")}"
        return postV2Json(hostBaseUrl, token, "chat/conversations/$convId/progress$querySuffix", request, pinnedCertificateSha256)
    }

    suspend fun submissionFrontier(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        val convId = extractConversationId(request)
        return postV2Json(hostBaseUrl, token, "chat/conversations/$convId/configuration", request, pinnedCertificateSha256)
    }

    suspend fun permissionConfiguration(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        val convId = extractConversationId(request)
        return postV2Json(hostBaseUrl, token, "chat/conversations/$convId/configuration", request, pinnedCertificateSha256)
    }

    suspend fun auxiliaryCommand(hostBaseUrl: String, token: String, action: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        require(action in setOf("prepare", "admit", "invoke", "inspect", "cancel"))
        return postV2Json(hostBaseUrl, token, "auxiliary/$action", request, pinnedCertificateSha256)
    }

    suspend fun agentRoomCommand(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "agent-rooms", request, pinnedCertificateSha256)

    suspend fun generativeUi(hostBaseUrl: String, token: String, operation: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        require(operation in GENERATIVE_UI_OPERATIONS)
        val convId = extractConversationId(request)
        return when (operation) {
            "surfaces" -> postV2Json(hostBaseUrl, token, "chat/conversations/$convId/ui-surfaces", request, pinnedCertificateSha256)
            "preview" -> postV2Json(hostBaseUrl, token, "chat/conversations/$convId/ui-surface-preview", request, pinnedCertificateSha256)
            "changes" -> postV2Json(hostBaseUrl, token, "chat/conversations/$convId/ui-surface-changes", request, pinnedCertificateSha256)
            "revision" -> postV2Json(hostBaseUrl, token, "chat/conversations/$convId/ui-surface-revision", request, pinnedCertificateSha256)
            "interactions" -> postV2Json(hostBaseUrl, token, "chat/conversations/$convId/ui-interactions", request, pinnedCertificateSha256)
            "queued-input" -> postV2Json(hostBaseUrl, token, "chat/conversations/$convId/events", request, pinnedCertificateSha256)
            "queued-input/cancel" -> postV2Json(hostBaseUrl, token, "chat/conversations/$convId/cancel", request, pinnedCertificateSha256)
            else -> error("Unsupported generative UI operation: $operation")
        }
    }

    suspend fun readAssistantJournal(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        val convId = extractConversationId(request)
        val payload = if (convId.isNotBlank() && !request.containsKey("conversation_id")) {
            JsonObject(request + ("conversation_id" to JsonPrimitive(convId)))
        } else {
            request
        }
        return postV2Json(hostBaseUrl, token, "chat/conversations", payload, pinnedCertificateSha256)
    }

    suspend fun observeRemoteConversation(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        val convId = extractConversationId(request)
        return postV2Json(hostBaseUrl, token, "chat/conversations/$convId/observe", request, pinnedCertificateSha256)
    }

    fun resumeRemoteConversation(
        hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = "",
    ): Flow<SseEvent> {
        val convId = extractConversationId(request)
        require(convId.isNotBlank()) { "Missing conversation_id for remote conversation resume" }
        val queryParts = listOf("expected_host_id", "client_id", "expected_run_id", "assistant_message_id")
            .mapNotNull { key -> request.nonBlankString(key)?.let { "$key=${URLEncoder.encode(it, "UTF-8")}" } }
        val querySuffix = if (queryParts.isEmpty()) "" else "?${queryParts.joinToString("&")}"
        return streamV2(
            hostBaseUrl = hostBaseUrl,
            token = token,
            path = "chat/conversations/$convId/observe$querySuffix",
            accept = "text/event-stream, application/json",
            pinnedCertificateSha256 = pinnedCertificateSha256,
        )
    }

    suspend fun requestWebManagementUrl(
        hostBaseUrl: String,
        token: String,
        target: String = "/settings#channels",
        pinnedCertificateSha256: String = ""
    ): String {
        val handoffTarget = runCatching {
            val response = postV2Json(
                hostBaseUrl = hostBaseUrl,
                token = token,
                path = "web-handoff",
                body = buildJsonObject { put("target", target) },
                pinnedCertificateSha256 = pinnedCertificateSha256,
            )
            (response["url"] as? JsonPrimitive)?.content?.takeIf { it.isNotBlank() }
                ?: (response["path"] as? JsonPrimitive)?.content?.takeIf { it.isNotBlank() }
        }.getOrNull()
        return webHostControlPlaneUrl(hostBaseUrl, handoffTarget ?: target)
            ?: webHostControlPlaneUrl(hostBaseUrl, target)
            ?: error("Web Agent Host returned an invalid management URL")
    }

    suspend fun getAgentSettings(
        hostBaseUrl: String,
        token: String,
        pinnedCertificateSha256: String = ""
    ): AgentSettingsResponse {
        var verifiedTransport: VerifiedHostTransport? = null
        val body = getV2Json(
            hostBaseUrl = hostBaseUrl,
            token = token,
            path = "agent/settings",
            pinnedCertificateSha256 = pinnedCertificateSha256,
            client = httpClientFactory.clientFor(hostBaseUrl, pinnedCertificateSha256),
            onRoute = { verifiedTransport = it },
        )
        return json.decodeFromJsonElement<AgentSettingsResponse>(body).copy(verifiedTransport = verifiedTransport)
    }

    suspend fun submitAgentPermissionDecision(
        hostBaseUrl: String,
        token: String,
        payload: Map<String, Any>,
        pinnedCertificateSha256: String = ""
    ) {
        val convId = payload["session_id"]?.toString()
            ?: payload["conversation_id"]?.toString()
            ?: "default"
        val reqId = payload["request_id"]?.toString()
            ?: payload["id"]?.toString()
            ?: ""
        val resolution = payload["resolution"] as? Map<*, *>
        if (resolution?.get("type") == "intervention") throw WebHostStatusException(422, "unsupported_intervention")
        val resolutionDecision = resolution?.get("decision")?.toString()?.lowercase()
        val decisionStr = payload["decision"]?.toString()?.lowercase() ?: resolutionDecision
        val allow = (payload["allow"] as? Boolean)
            ?: (payload["approved"] as? Boolean)
            ?: (decisionStr == "allow" || decisionStr == "approve" || decisionStr == "allow_once" || decisionStr == "allow_conversation" || decisionStr == "allow_always")
        val scope = payload["scope"]?.toString()?.takeIf { it.isNotBlank() }
            ?: when {
                decisionStr == "allow_always" -> "always"
                decisionStr == "allow_conversation" || payload["remember_for_conversation"] == true -> "session"
                else -> "once"
            }
        v2RespondPermission(
            hostBaseUrl = hostBaseUrl,
            token = token,
            conversationId = convId,
            requestId = reqId,
            allow = allow,
            scope = scope,
            pinnedCertificateSha256 = pinnedCertificateSha256,
        )
    }

    suspend fun cancelAdmittedRemoteSubmission(
        hostBaseUrl: String,
        token: String,
        identity: RemoteSubmissionIdentity,
        pinnedCertificateSha256: String = ""
    ) {
        identity.validate()
        postV2Json(hostBaseUrl, token, "chat/conversations/${identity.conversationId}/cancel",
            buildJsonObject { put("identity", identity.wire()) }, pinnedCertificateSha256)
    }

    suspend fun submitAgentDeviceToolResult(
        hostBaseUrl: String,
        token: String,
        payload: Map<String, Any>,
        pinnedCertificateSha256: String = ""
    ) {
        val convId = payload["session_id"]?.toString()?.takeIf { it.isNotBlank() }
            ?: payload["conversation_id"]?.toString().orEmpty()
        postV2Json(
            hostBaseUrl,
            token,
            "chat/conversations/$convId/device-tool",
            MobileCrypto.payloadJsonObject(payload),
            pinnedCertificateSha256,
        )
    }

    private fun normalizedTaskPayload(request: JsonObject, receiptOnly: Boolean, includeMessageId: Boolean): Pair<String, JsonObject> {
        val convId = extractConversationId(request)
        val taskId = request.nonBlankString("task_id", "taskId")
        val hostId = request.nonBlankString("expected_host_id", "hostId")
        val parentRunId = request.nonBlankString("parent_run_id", "parentRunId")
        val messageId = if (includeMessageId) request.nonBlankString("message_id", "messageId") else null
        val payload = buildJsonObject {
            request.forEach { (k, v) -> put(k, v) }
            put("receipt_only", receiptOnly)
            put("receiptOnly", receiptOnly)
            if (convId.isNotBlank() && "conversation_id" !in request) put("conversation_id", convId)
            if (hostId != null && "expected_host_id" !in request) put("expected_host_id", hostId)
            if (taskId != null && "task_id" !in request) put("task_id", taskId)
            if (parentRunId != null && "parent_run_id" !in request) put("parent_run_id", parentRunId)
            if (messageId != null && "message_id" !in request) put("message_id", messageId)
        }
        return convId to payload
    }

    suspend fun taskCancellationCommand(
        hostBaseUrl: String, token: String, request: JsonObject, receiptOnly: Boolean, pinnedCertificateSha256: String = "",
    ): JsonObject {
        val (convId, payload) = normalizedTaskPayload(request, receiptOnly, includeMessageId = false)
        val taskId = request.nonBlankString("taskId", "task_id")
        val path = if (taskId != null) "chat/conversations/$convId/tasks/$taskId/stop" else "chat/conversations/$convId/cancel"
        return postV2Json(hostBaseUrl, token, path, payload, pinnedCertificateSha256)
    }

    suspend fun taskGuidanceCommand(
        hostBaseUrl: String, token: String, request: JsonObject, receiptOnly: Boolean, pinnedCertificateSha256: String = "",
    ): JsonObject {
        val (convId, payload) = normalizedTaskPayload(request, receiptOnly, includeMessageId = true)
        return postV2Json(hostBaseUrl, token, "chat/conversations/$convId/messages", payload, pinnedCertificateSha256)
    }

    fun streamAgentTaskEvents(
        hostBaseUrl: String, token: String, conversationId: String, afterCursor: Long, pinnedCertificateSha256: String = "",
    ): Flow<SseEvent> {
        val query = if (afterCursor > 0L) "?afterCursor=$afterCursor" else ""
        return streamV2(hostBaseUrl, token, "chat/conversations/$conversationId/tasks/events$query", pinnedCertificateSha256 = pinnedCertificateSha256)
    }

    suspend fun remoteSubmission(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        val convId = extractConversationId(request)
        return postV2Json(hostBaseUrl, token, "chat/conversations/$convId", request, pinnedCertificateSha256)
    }

    fun streamBoundAgentRequest(
        hostBaseUrl: String,
        token: String,
        submission: FrozenRemoteSubmission,
        pinnedCertificateSha256: String = "",
    ): Flow<SseEvent> {
        val payload = submission.wireRequest()
        return streamV2Payload(
            hostBaseUrl = hostBaseUrl,
            token = token,
            conversationId = submission.identity.conversationId,
            payload = payload,
            pinnedCertificateSha256 = pinnedCertificateSha256,
        )
    }
}

internal fun prepareBoundAgentStreamPayload(req: JsonObject): JsonObject {
    val messages = req["messages"] as? JsonArray
    val lastUserMessage = messages
        ?.lastOrNull { (it as? JsonObject)?.get("role")?.let { r -> (r as? JsonPrimitive)?.contentOrNull } == "user" }
        as? JsonObject
        ?: (messages?.lastOrNull() as? JsonObject)

    val contentElement = lastUserMessage?.get("content")
    val extractedText = when (contentElement) {
        is JsonPrimitive -> contentElement.contentOrNull.orEmpty()
        is JsonArray -> contentElement.mapNotNull { part ->
            val obj = part as? JsonObject ?: return@mapNotNull null
            (obj["text"] as? JsonPrimitive)?.contentOrNull
                ?: (obj["content"] as? JsonPrimitive)?.contentOrNull
        }.joinToString("\n")
        else -> ""
    }
    val prompt = extractedText.ifEmpty {
        (req["content"] as? JsonPrimitive)?.contentOrNull
            ?: (req["prompt"] as? JsonPrimitive)?.contentOrNull
            ?: ""
    }

    val mergedAttachments = buildList<JsonElement> {
        val seenDataUrls = mutableSetOf<String>()
        fun addAttachment(element: JsonElement) {
            val obj = element as? JsonObject
            val dataUrl = (obj?.get("dataUrl") as? JsonPrimitive)?.contentOrNull
                ?: (obj?.get("data_url") as? JsonPrimitive)?.contentOrNull
            if (dataUrl != null && !seenDataUrls.add(dataUrl)) return
            add(element)
        }
        (req["attachments"] as? JsonArray)?.forEach(::addAttachment)
        (lastUserMessage?.get("attachments") as? JsonArray)?.forEach(::addAttachment)
        if (contentElement is JsonArray) {
            var imageIndex = 0
            for (part in contentElement) {
                val obj = part as? JsonObject ?: continue
                val type = (obj["type"] as? JsonPrimitive)?.contentOrNull
                if (type != "image_url" && obj["image_url"] == null) continue
                val url = ((obj["image_url"] as? JsonObject)?.get("url") as? JsonPrimitive)?.contentOrNull
                    ?: (obj["url"] as? JsonPrimitive)?.contentOrNull
                    ?: continue
                if (url.isBlank() || !seenDataUrls.add(url)) continue
                imageIndex++
                val mimeType = if (url.startsWith("data:")) {
                    url.removePrefix("data:").substringBefore(';').substringBefore(',').trim().takeIf { it.isNotEmpty() }
                } else null
                val ext = mimeType?.substringAfter('/')?.substringBefore('+')?.takeIf { it.isNotBlank() } ?: "png"
                val name = (obj["name"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
                    ?: "image-$imageIndex.$ext"
                add(buildJsonObject {
                    put("name", name)
                    put("dataUrl", url)
                    if (mimeType != null) put("mimeType", mimeType)
                })
            }
        }
    }

    val modelIntent = req["model_intent"] as? JsonObject
    val modelId = (req["modelId"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
        ?: (req["model_id"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
        ?: (modelIntent?.get("profile_id") as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
        ?: (modelIntent?.get("model_id") as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
        ?: (modelIntent?.get("modelId") as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
    val reasoningEffort = (req["reasoningEffort"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
        ?: (req["reasoning_effort"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
    val permissionProfile = (req["permissionProfile"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
        ?: (req["permission_profile"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
    val selectedExperts = req["selected_experts"] as? JsonArray
    val deviceBridge = req["device_bridge"] as? JsonObject

    return buildJsonObject {
        req.forEach { (key, value) -> put(key, value) }
        put("content", prompt)
        if (messages != null && messages.isNotEmpty()) put("messages", messages)
        if (mergedAttachments.isNotEmpty()) put("attachments", JsonArray(mergedAttachments))
        if (!modelId.isNullOrBlank()) put("modelId", modelId)
        if (!reasoningEffort.isNullOrBlank()) put("reasoningEffort", reasoningEffort)
        if (!permissionProfile.isNullOrBlank()) put("permissionProfile", permissionProfile)
        if (selectedExperts != null && selectedExperts.isNotEmpty()) put("selected_experts", selectedExperts)
        if (deviceBridge != null) put("device_bridge", deviceBridge)
        if (modelIntent != null) put("model_intent", modelIntent)


    }
}

class WebHostStatusException(
    val statusCode: Int,
    val errorCode: String? = null,
    val expertRejection: JsonObject? = null,
    val verificationRoute: VerifiedHostTransport? = null,
    val canonicalError: CanonicalError? = null,
) : IllegalStateException(
    canonicalError?.userMessage?.takeIf { it.isNotBlank() }
        ?: ("Web Host request failed ($statusCode)" + (errorCode?.let { ": $it" } ?: ""))
)

internal fun boundedWebHostErrorCode(error: JsonObject): String? =
    ((error["code"] as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { it.isString }?.content
        ?: (error["error"] as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { it.isString }?.content)
        ?.takeIf { it.matches(Regex("[a-z][a-z0-9_]{0,95}")) }

/** Only bounded source identities are retained; arbitrary Host error text is never journaled. */
internal fun boundedExpertRejection(value: JsonObject): JsonObject? {
    if (value["code"] != JsonPrimitive("expert_admission_rejected") || value["definitive_rejection"] != JsonPrimitive(true)) return null
    val fields = listOf("host_id", "client_id", "conversation_id", "submission_id", "user_message_id")
    if (fields.any { key -> (value[key] as? JsonPrimitive)?.let { !it.isString || it.content.isBlank() || it.content.length > 512 || it.content.any(Char::isISOControl) } != false }) return null
    return buildJsonObject { put("code", "expert_admission_rejected"); put("definitive_rejection", true); fields.forEach { put(it, value.getValue(it)) } }
}

/** Shared production control transport; a 4xx is never a successful absence. */
internal suspend fun postEncryptedWebHostRequest(client: HttpClient, url: String, token: String,
    request: JsonObject, maximumRequestBytes: Int = 64 * 1024,
    maximumResponseBytes: Int = 16 * 1024 * 1024): JsonObject {
    require(maximumResponseBytes in 1..16 * 1024 * 1024)
    require(request.toString().toByteArray(Charsets.UTF_8).size <= maximumRequestBytes)
    val body = NolaJson.Wire.encodeToString(MobileCrypto.encryptJsonObject(request, token))
    return client.preparePost(url) {
        mobileAuthHeaders(token, "POST", url, body = body).forEach { (name, value) -> header(name, value) }
        header("Accept", "application/json")
        header("X-Nola-Mobile-Crypto", "aes-gcm-v1")
        setBody(TextContent(body, ContentType.Application.Json))
    }.execute { response ->
        if (response.status.value !in 200..299) {
            // Only an authenticated, bounded protocol code is exposed; never log arbitrary Host text.
            var expertRejection: JsonObject? = null
            var canonicalError: CanonicalError? = null
            val code = try {
                val errorBytes = response.bodyAsChannel().readRemaining(16_385).readBytes()
                require(errorBytes.size <= 16_384)
                val errorEnvelope = Json.decodeFromString<EncryptedEnvelope>(errorBytes.decodeToString(throwOnInvalidSequence = true))
                val error = MobileCrypto.decryptJsonObject(errorEnvelope, token)
                expertRejection = boundedExpertRejection(error)
                canonicalError = CanonicalErrorParser.parseFromJsonObject(error, response.status.value)
                boundedWebHostErrorCode(error) ?: canonicalError?.code
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) { null }
            throw WebHostStatusException(response.status.value, code, expertRejection, canonicalError = canonicalError)
        }
        // Read at most one byte beyond the wire budget, including chunked responses.
        // Streaming execute also closes the response when validation throws.
        val bytes = response.bodyAsChannel().readRemaining(maximumResponseBytes.toLong() + 1).readBytes()
        require(bytes.size <= maximumResponseBytes) { "Web Host response exceeds byte limit" }
        val envelope = Json.decodeFromString<EncryptedEnvelope>(bytes.decodeToString(throwOnInvalidSequence = true))
        MobileCrypto.decryptJsonObject(envelope, token)
    }
}

internal fun mobileAuthHeaders(
    token: String,
    method: String,
    url: String,
    timestamp: Long = System.currentTimeMillis() / 1_000L,
    nonce: String = UUID.randomUUID().toString().lowercase(),
    body: String = ""
): Map<String, String> {
    val bodyDigest = MessageDigest.getInstance("SHA-256")
        .digest(body.toByteArray(Charsets.UTF_8))
        .joinToString("") { "%02x".format(it.toInt() and 0xff) }
    val proof = mobileAuthProof(token, method, url, timestamp, nonce, bodyDigest)
    return mapOf(
        "X-Nola-Mobile-Timestamp" to timestamp.toString(),
        "X-Nola-Mobile-Nonce" to nonce,
        "X-Nola-Mobile-Body-SHA256" to bodyDigest,
        "X-Nola-Mobile-Auth" to proof
    )
}

/** Match a frozen credential without consuming/re-serializing the HTTP body. */
internal fun mobileAuthProof(token: String, method: String, url: String,
    timestamp: Long, nonce: String, bodyDigest: String): String {
    val path = runCatching { URI(url).rawPath + (URI(url).rawQuery?.let { "?$it" } ?: "") }.getOrDefault("/")
    val message = "v1\n${method.trim().uppercase()}\n$path\n$timestamp\n${nonce.trim()}\n$bodyDigest"
    val mac = Mac.getInstance("HmacSHA256")
    mac.init(SecretKeySpec(token.toByteArray(Charsets.UTF_8), "HmacSHA256"))
    return Base64.getUrlEncoder().withoutPadding().encodeToString(mac.doFinal(message.toByteArray(Charsets.UTF_8)))
}

internal fun normalizeWebHostBaseUrl(raw: String): String {
    var value = raw.trim()
    if (value.isBlank()) return ""
    if (!value.startsWith("http://", ignoreCase = true) && !value.startsWith("https://", ignoreCase = true)) {
        value = "http://$value"
    }
    value = value.substringBefore('#').substringBefore('?').trimEnd('/')
    return value
        .replace(Regex("/api/mobile(?:/.*)?$", RegexOption.IGNORE_CASE), "")
        .replace(Regex("/api(?:/.*)?$", RegexOption.IGNORE_CASE), "")
        .replace(Regex("/v\\d+(?:/.*)?$", RegexOption.IGNORE_CASE), "")
        .trimEnd('/')
}

internal fun isLocalOrPrivateWebHost(raw: String): Boolean {
    val uri = runCatching { URI(normalizeWebHostBaseUrl(raw)) }.getOrNull() ?: return false
    if (uri.userInfo != null) return false
    val host = uri.host?.trim()?.trim('[', ']')?.lowercase().orEmpty()
    if (host.isEmpty()) return false
    if (host == "localhost" || host == "localhost.localdomain" || host.endsWith(".localhost") || host.endsWith(".local")) {
        return true
    }
    if (host == "::1" || host == "0:0:0:0:0:0:0:1") return true
    if (host.contains(':')) {
        val firstGroup = host.substringBefore(':').toIntOrNull(16) ?: return false
        return firstGroup in 0xfc00..0xfdff || firstGroup in 0xfe80..0xfebf
    }
    val labels = host.split('.')
    if (labels.size != 4) return false
    val parts = labels.mapNotNull(String::toIntOrNull)
    if (parts.size != 4 || parts.any { it !in 0..255 }) return false
    return parts[0] == 10 ||
        parts[0] == 127 ||
        (parts[0] == 172 && parts[1] in 16..31) ||
        (parts[0] == 192 && parts[1] == 168) ||
        (parts[0] == 169 && parts[1] == 254)
}

internal fun isAllowedWebHostTransport(raw: String): Boolean {
    val uri = runCatching { URI(normalizeWebHostBaseUrl(raw)) }.getOrNull() ?: return false
    if (uri.userInfo != null) return false
    val scheme = uri.scheme?.lowercase() ?: return false
    if (scheme == "https") return !uri.host.isNullOrBlank()
    if (scheme != "http") return false
    return isLocalOrPrivateWebHost(raw)
}

internal fun webHostV2ApiUrl(hostBaseUrl: String, path: String): String {
    val base = normalizeWebHostBaseUrl(hostBaseUrl)
    return "$base/api/mobile/${path.trimStart('/')}"
}

internal fun webHostControlPlaneUrl(hostBaseUrl: String, path: String): String? {
    val base = runCatching { URI(normalizeWebHostBaseUrl(hostBaseUrl)) }.getOrNull() ?: return null
    val scheme = base.scheme ?: return null
    val host = base.host ?: return null
    val requested = runCatching { URI(path.trim()) }.getOrNull()
    if (requested?.isAbsolute == true) {
        return requested.takeIf { it.scheme == "http" || it.scheme == "https" }?.toString()
    }
    val cleanPath = requested?.path.orEmpty().trimStart('/').ifEmpty { "settings" }
    return runCatching {
        URI(scheme, null, host, base.port, "/$cleanPath", requested?.query, requested?.fragment).toString()
    }.getOrNull()
}

private fun JsonObject.nonBlankString(vararg keys: String): String? =
    keys.firstNotNullOfOrNull { (this[it] as? JsonPrimitive)?.takeIf { p -> p.isString }?.content?.takeIf { s -> s.isNotBlank() } }

private fun encodeUrlSegment(value: String): String =
    URLEncoder.encode(value, Charsets.UTF_8.name()).replace("+", "%20").replace("*", "%2A").replace("%7E", "~")

internal fun buildWebHostAgentRequestBody(
    messages: List<JsonObject>,
    conversationId: String?,
    allowLocalDevTools: Boolean,
    maxIterations: Int,
    timezone: String,
    language: String,
    agentMode: Boolean,
    permissionProfile: AndroidAgentPermissionMode = AndroidAgentPermissionMode.WorkspaceAuto,
    responseStyle: String,
    customSystemPrompt: String,
    nativeAppHostId: String,
    expectedHostId: String = "",
    clientId: String = "",
    deviceBridge: JsonObject? = null,
    executionBackend: String = "nola",
    externalSessionId: String = "",
    submissionId: String? = null,
    queuedUserCommandId: String? = null,
): Map<String, Any?> = buildMap {
    submissionId?.let {
        require(it.isNotBlank() && !conversationId.isNullOrBlank())
        put("submission_id", it); put("user_message_id", it); put("assistant_message_id", "$it:assistant")
    }
    queuedUserCommandId?.let {
        require(it == submissionId && it.isNotEmpty() && it.toByteArray(Charsets.UTF_8).size <= 128 &&
            it.trim() == it && it.none(Char::isISOControl)) { "Invalid queued UI command identity" }
        require(executionBackend == "nola" && externalSessionId.isEmpty())
        put("queued_user_command_id", it)
        put("user_message_id", "ui:$it:user")
    }
    put("messages", messages)
    put("allow_local_dev_tools", allowLocalDevTools)
    put("max_iterations", maxIterations)
    put("timezone", timezone)
    if (language.isNotBlank()) {
        put("language", language)
    }
    put("agent_mode", agentMode)
    put("permission_profile", permissionProfile.wireValue)
    if (responseStyle.isNotBlank()) {
        put("response_style", responseStyle)
    }
    if (customSystemPrompt.isNotBlank()) {
        put("custom_system_prompt", customSystemPrompt)
    }
    if (nativeAppHostId.isNotBlank()) {
        put("native_app_host_id", nativeAppHostId)
    }
    if (!conversationId.isNullOrEmpty()) {
        put("conversationId", conversationId)
    }
    if (expectedHostId.isNotBlank()) {
        put("expected_host_id", expectedHostId)
    }
    if (clientId.isNotBlank()) {
        put("client_id", clientId)
    }
    if (deviceBridge != null) {
        put("device_bridge", deviceBridge)
    }
    put("execution_backend", executionBackend.ifBlank { "nola" })
    if (externalSessionId.isNotBlank()) {
        put("external_session_id", externalSessionId)
    }
}

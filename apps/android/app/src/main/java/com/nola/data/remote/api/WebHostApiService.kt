package com.nola.data.remote.api

import com.nola.data.remote.dto.VerifyNodes
import com.nola.data.remote.dto.HostConversationProject
import com.nola.data.remote.dto.WorkerTask
import com.nola.data.remote.dto.sameVerifyOwner
import com.nola.data.remote.dto.WorkerTaskReceipt
import com.nola.data.remote.dto.WorkerTaskIssue
import com.nola.data.remote.dto.VerifyDestination
import io.ktor.client.plugins.timeout
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import com.nola.data.remote.dto.WorkerTarget
import com.nola.data.remote.dto.WorkerInvitation
import com.nola.data.remote.dto.WorkerAccess
import com.nola.data.remote.dto.WorkerAccessList
import com.nola.data.remote.dto.WorkerAccessReceipt
import com.nola.data.remote.dto.WorkerIssue
import com.nola.data.remote.dto.VerifyRuns
import com.nola.data.remote.dto.VerifyRun
import com.nola.data.remote.dto.VerifyReceipt
import com.nola.data.remote.dto.VerifyRunSummary
import com.nola.data.remote.dto.VerifyDecision
import com.nola.core.AndroidAgentPermissionMode
import com.nola.core.CanonicalError
import com.nola.core.CanonicalErrorParser
import com.nola.core.NolaJson
import com.nola.llm.provider.WebAgentProvider
import com.nola.data.local.ConversationControlPatch
import com.nola.data.local.ConversationRuntimeSnapshot
import com.nola.data.local.ConversationRuntimeSnapshotDecoder
import com.nola.data.local.SubagentRoutingConfig
import com.nola.data.remote.dto.AgentSettingsResponse
import com.nola.data.remote.dto.BotConversationReceipt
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
import io.ktor.client.request.prepareGet
import io.ktor.client.request.preparePost
import io.ktor.client.request.request
import io.ktor.client.request.setBody
import io.ktor.client.statement.bodyAsChannel
import io.ktor.http.ContentType
import io.ktor.http.HttpMethod
import io.ktor.http.content.TextContent
import io.ktor.utils.io.core.readBytes
import io.ktor.utils.io.readRemaining
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.onStart
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.net.URI
import java.net.URLEncoder
import java.security.MessageDigest
import java.util.Base64
import java.util.Locale
import java.util.UUID
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import javax.inject.Inject
import javax.inject.Singleton

/** Less than the time limit of a control request. */
private const val FOLLOW_WAIT_MS = 6_000

private val GENERATIVE_UI_PATHS: Map<String, String> = mapOf(
    "surfaces" to "ui-surfaces",
    "preview" to "ui-surface-preview",
    "changes" to "ui-surface-changes",
    "revision" to "ui-surface-revision",
    "interactions" to "ui-interactions",
    "queued-input" to "events",
    "queued-input/cancel" to "cancel",
)

internal val GENERATIVE_UI_OPERATIONS: Set<String> = GENERATIVE_UI_PATHS.keys

@Singleton
class WebHostApiService @Inject constructor(
    private val httpClient: HttpClient,
    private val sseClient: SseClient,
    private val httpClientFactory: WebHostHttpClientFactory
) {
    private val json = NolaJson.Wire
    @Volatile private var handoff: HandoffLease? = null

    private fun handoffFor(address: String, token: String, pin: String, path: String): HandoffLease? {
        val lease = handoff?.takeIf { it.matches(address, token, pin, path) } ?: return null
        if (!lease.valid()) {
            lease.invalidated.value = true
            throw WebHostStatusException(409, "handoff_expired")
        }
        return lease
    }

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

    private fun encodeWireBody(body: JsonObject, token: String): String =
        if (token.isNotBlank()) json.encodeToString(MobileCrypto.encryptJsonObject(body, token)) else body.toString()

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
        readDeleteResult: Boolean = false,
        explicitLease: HandoffLease? = null,
    ): JsonObject {
        val url = webHostV2ApiUrl(hostBaseUrl, path)
        val useMobileCrypto = token.isNotBlank()
        val bodyText = body?.let { encodeWireBody(it, token) }
        // Shared endpoints have no owner in the URL. Never grant access to an
        // unscoped slash command or another conversation mentioned in the prompt.
        val scopedPath = if (path == "chat/slash-commands/execute" || path == "verify/runs" ||
            path.startsWith("verify/runs/") && path.endsWith("/cancel")) {
            body?.nonBlankString("conversation_id")?.let { "chat/conversations/" + encodeUrlSegment(it) } ?: path
        } else path
        val lease = explicitLease?.also { require(it.matches(hostBaseUrl, token, pinnedCertificateSha256, path)) }
            ?: handoffFor(hostBaseUrl, token, pinnedCertificateSha256, scopedPath)
        val response = client.request(url) {
            this.method = method
            if (method == HttpMethod.Post && path == "verify/runs") {
                timeout { requestTimeoutMillis = 90_000; socketTimeoutMillis = 90_000 }
            }
            if (path.endsWith("/side-question") || path.endsWith("/side-question/promote")) timeout { requestTimeoutMillis = 65_000; socketTimeoutMillis = 65_000 }
            if (path.substringBefore('?').endsWith("/handoff")) timeout { requestTimeoutMillis = 5_000; socketTimeoutMillis = 5_000 }
            lease?.let { header("X-Nola-Handoff-Key", it.key) }
            header("X-Nola-Client", "android")
            header("Accept", "application/json")
            // Core words what it answers for this reader.
            header("Accept-Language", Locale.getDefault().toLanguageTag())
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
        val text = if (!readDeleteResult && method == HttpMethod.Delete && status in 200..299) "" else response.body<String>()
        if (status !in 200..299) {
            if (status == 409) {
                val code = boundedWebHostErrorCode(decryptOrParseJsonObject(text, token))
                if (code == "conversation_locked" || code == "handoff_expired") {
                    lease?.invalidated?.value = true
                    throw WebHostStatusException(status, code)
                }
            }
            if (path.substringBefore('?').endsWith("/handoff") || path.endsWith("/side-question") || path.endsWith("/side-question/promote") || path.contains("/transcript?") ||
                (path == "chat/conversations" && body?.get("handoff_only") == JsonPrimitive(true))) {
                throw WebHostStatusException(status, boundedWebHostErrorCode(decryptOrParseJsonObject(text, token)))
            }
            if (method == HttpMethod.Delete) error("WebHost v2 DELETE $path failed ($status)")
            val decryptedBody = decryptErrorText(text, token)
            val queueConflict = status == 409 && path.startsWith("chat/conversations/") &&
                (path.endsWith("/queue") || path.endsWith("/steer"))
            if (path.startsWith("verify/") || queueConflict) {
                val payload = runCatching { json.parseToJsonElement(decryptedBody) as? JsonObject }.getOrNull()
                throw WebHostStatusException(status, payload?.let(::boundedWebHostErrorCode))
            }
            // Core explains a refused action on dispatched work itself, in the language of the request.
            if (path.startsWith("orchestration/")) {
                val message = runCatching { (json.parseToJsonElement(decryptedBody) as? JsonObject)?.nonBlankString("message") }.getOrNull()
                if (message != null) error(message)
            }
            val canonicalError = CanonicalErrorParser.parseFromJson(decryptedBody, status)
            if (onRoute != null || canonicalError != null) {
                throw WebHostStatusException(status, canonicalError?.code, verificationRoute = route, canonicalError = canonicalError)
            }
            val label = if (method == HttpMethod.Post) "rejected $path" else "${method.value} $path failed"
            error("WebHost v2 $label ($status): $decryptedBody")
        }
        route?.let { onRoute?.invoke(it) }
        return if (text.isEmpty()) JsonObject(emptyMap()) else decryptOrParseJsonObject(text, token)
    }

    private suspend fun postV2Json(hostBaseUrl: String, token: String, path: String, body: JsonObject, pinnedCertificateSha256: String): JsonObject =
        requestV2Json(HttpMethod.Post, hostBaseUrl, token, path, body, pinnedCertificateSha256)

    private suspend fun patchV2Json(hostBaseUrl: String, token: String, path: String, body: JsonObject, pinnedCertificateSha256: String): JsonObject =
        requestV2Json(HttpMethod.Patch, hostBaseUrl, token, path, body, pinnedCertificateSha256)

    private suspend fun getV2Json(
        hostBaseUrl: String, token: String, path: String, pinnedCertificateSha256: String,
        client: HttpClient = httpClientFactory.controlClientFor(hostBaseUrl, pinnedCertificateSha256),
        onRoute: ((VerifiedHostTransport) -> Unit)? = null,
        retry: Boolean = false,
    ): JsonObject = AndroidHostReadGate.read(hostBaseUrl, retry = retry) {
        requestV2Json(HttpMethod.Get, hostBaseUrl, token, path, null, pinnedCertificateSha256, client, onRoute)
    }

    suspend fun v2CreateConversation(
        hostBaseUrl: String, token: String, title: String = "", pinnedCertificateSha256: String = "",
        permission: AndroidAgentPermissionMode? = null,
    ): String = postV2Json(hostBaseUrl, token, "chat/conversations", buildJsonObject {
        put("title", title)
        permission?.let { put("permissionProfile", it.wireValue) }
    }, pinnedCertificateSha256).nonBlankString("conversationId") ?: error("WebHost v2 returned no conversationId")

    internal suspend fun computerConversations(
        host: WebAgentProvider.Config, offset: Int = 0, limit: Int = 500, expectedEpoch: String? = null,
    ): ComputerConversationPage {
        require(offset >= 0 && limit in 1..500 && host.expectedHostId.isNotBlank())
        return decodeComputerConversations(postV2Json(host.hostBaseUrl, host.token, "chat/conversations", buildJsonObject {
            put("operation", "list")
            put("expected_host_id", host.expectedHostId)
            put("handoff_only", true)
            put("locale", Locale.getDefault().toLanguageTag())
            expectedEpoch?.let { put("expected_source_store_epoch", it) }
            put("offset", offset)
            put("limit", limit)
        }, host.pinnedCertificateSha256), host.expectedHostId, offset)
    }

    private fun JsonObject.requireHost(host: WebAgentProvider.Config): JsonObject = also {
        require(host.expectedHostId.isNotBlank() && it["source_host_id"] == JsonPrimitive(host.expectedHostId))
    }

    internal suspend fun handoffStatus(host: WebAgentProvider.Config, id: String): HandoffStatus {
        val path = "chat/conversations/${encodeUrlSegment(id)}/handoff?expected_host_id=${encodeUrlSegment(host.expectedHostId)}"
        val response = getV2Json(host.hostBaseUrl, host.token, path, host.pinnedCertificateSha256).requireHost(host)
        return HandoffStatus.decode(response, id)
    }

    @Synchronized
    internal fun forgetHandoff(lease: HandoffLease) {
        if (handoff === lease) handoff = null
        lease.invalidated.value = true
    }

    internal suspend fun changeHandoff(lease: HandoffLease, action: String): HandoffStatus {
        val host = lease.host
        require(action in setOf("acquire", "renew", "release"))
        val started = lease.elapsedNanos()
        if (action == "release") forgetHandoff(lease)
        if (action == "renew") require(handoff === lease && lease.valid())
        val result = requestV2Json(HttpMethod.Post, host.hostBaseUrl, host.token,
            "chat/conversations/${encodeUrlSegment(lease.conversation)}/handoff",
            buildJsonObject {
                put("action", action)
                put("expected_host_id", host.expectedHostId)
                lease.storeEpoch?.let { put("expected_source_store_epoch", it) }
            },
            host.pinnedCertificateSha256, explicitLease = lease)
        val status = HandoffStatus.decode(result.requireHost(host), lease.conversation)
        if (action == "release") require(!status.owned)
        else synchronized(this) {
            require(handoff == null || handoff === lease)
            lease.accepted(status, started)
            handoff = lease
        }
        return status
    }

    internal suspend fun sideAnswer(host: WebAgentProvider.Config, id: String, question: String, locale: String): String =
        decodeSideAnswer(postV2Json(host.hostBaseUrl, host.token, "chat/conversations/${encodeUrlSegment(id)}/side-question",
            buildJsonObject { put("question", question); put("locale", locale); put("expected_host_id", host.expectedHostId) },
            host.pinnedCertificateSha256).requireHost(host), id)

    internal suspend fun promoteSideQuestion(
        host: WebAgentProvider.Config, id: String, question: String, answer: String, locale: String,
    ): Pair<String, String?> {
        val response = postV2Json(host.hostBaseUrl, host.token, "chat/conversations/${encodeUrlSegment(id)}/side-question/promote",
            buildJsonObject {
                put("question", question); put("answer", answer); put("locale", locale)
                put("expected_host_id", host.expectedHostId)
            },
            host.pinnedCertificateSha256).requireHost(host)
        require(response["source_conversation_id"] == JsonPrimitive(id))
        val promoted = decodePromotedSideConversation(response)
        require(promoted != id)
        return promoted to response["title"]?.jsonPrimitive?.contentOrNull?.takeIf(String::isNotBlank)
    }

    internal suspend fun transcriptPage(host: WebAgentProvider.Config, id: String, offset: Long, revision: Long?, locale: String): TranscriptPage {
        val path = "chat/conversations/${encodeUrlSegment(id)}/transcript?offset=$offset&limit=65536&locale=${encodeUrlSegment(locale)}" +
            "&expected_host_id=${encodeUrlSegment(host.expectedHostId)}" + (revision?.let { "&revision=$it" } ?: "")
        return TranscriptPage.decode(getV2Json(host.hostBaseUrl, host.token, path, host.pinnedCertificateSha256)
            .requireHost(host), id, offset, revision)
    }

    private suspend fun pairedConfiguration(host: WebAgentProvider.Config, id: String): JsonObject {
        val path = "chat/conversations/${encodeUrlSegment(id)}/configuration?expected_host_id=${encodeUrlSegment(host.expectedHostId)}"
        return getV2Json(host.hostBaseUrl, host.token, path, host.pinnedCertificateSha256, onRoute = {})
            .requireHost(host).also { require(it.getValue("result").jsonObject["conversationId"] == JsonPrimitive(id)) }
    }

    internal suspend fun conversationResourceChunk(
        host: WebAgentProvider.Config, id: String, resourceId: String, epoch: String?,
        offset: Long, limit: Int,
    ): JsonObject {
        require(host.expectedHostId.isNotBlank() && host.token.isNotBlank())
        val path = "chat/conversations/" + encodeUrlSegment(id) + "/resources/" + encodeUrlSegment(resourceId) + "/chunk"
        return postV2Json(host.hostBaseUrl, host.token, path, buildJsonObject {
            put("expected_host_id", host.expectedHostId)
            epoch?.let { put("expected_source_store_epoch", it) }
            put("offset_bytes", offset)
            put("limit_bytes", limit)
        }, host.pinnedCertificateSha256)
    }

    private suspend fun pairedMessages(host: WebAgentProvider.Config, id: String): JsonObject =
        postV2Json(host.hostBaseUrl, host.token, "chat/conversations/${encodeUrlSegment(id)}/messages", buildJsonObject {
            put("operation", "history")
            put("messages_only", true)
            put("expected_host_id", host.expectedHostId)
        }, host.pinnedCertificateSha256).requireHost(host)

    private fun historyTitle(header: JsonObject, history: JsonObject): HostHistoryTitle? {
        val epoch = header.nonBlankString("source_store_epoch") ?: return null
        if (history.nonBlankString("source_store_epoch") != epoch) return null
        val configuration = header.getValue("result").jsonObject
        val transcript = history.getValue("result").jsonObject
        if (transcript["conversationId"] != configuration["conversationId"] || transcript["hasMore"] != JsonPrimitive(false)) return null
        // A receipt's user_message_id can differ from the persisted event ID (msg-{seq}).
        val first = transcript.getValue("messages").jsonArray.firstOrNull { it.jsonObject["role"] == JsonPrimitive("user") }
            ?.jsonObject?.nonBlankString("id") ?: return null
        return HostHistoryTitle(configuration.nonBlankString("title") ?: return null, first)
    }

    internal suspend fun hostHistoryTitle(host: WebAgentProvider.Config, id: String): HostHistoryTitle? =
        historyTitle(pairedConfiguration(host, id), pairedMessages(host, id))

    /** With [shown] the Host answers as soon as the running reply moved on from it. */
    suspend fun v2ChatHistory(
        host: WebAgentProvider.Config, localId: String, remoteId: String, checkExists: Boolean, shown: WebHostChatHistory? = null,
    ): WebHostChatHistory? {
        val path = "chat/conversations/" + encodeUrlSegment(remoteId)
        val configuration = if (checkExists) {
            try { pairedConfiguration(host, remoteId) }
            catch (failure: WebHostStatusException) { if (failure.statusCode == 404) return null; throw failure }
        } else null
        val follow = shown?.follow?.let { "?follow=${encodeUrlSegment(it)}&wait_ms=$FOLLOW_WAIT_MS" }.orEmpty()
        val progress = getV2Json(host.hostBaseUrl, host.token, "$path/progress$follow", host.pinnedCertificateSha256)
        if (shown != null) {
            val live = decodeWebHostProgress(remoteId, host.expectedHostId, progress)
            if (live.continues(shown)) return live.copy(messages = shown.messages, surfaces = shown.surfaces)
        }
        val history = pairedMessages(host, remoteId)
        val backend = configuration?.getValue("result")?.jsonObject?.nonBlankString("executionBackend", "execution_backend")
        return decodeWebHostChatHistory(localId, remoteId, host.expectedHostId, progress, history).copy(
            title = configuration?.let { historyTitle(it, history) },
            executionBackend = if (backend == "nola-v2") "nola" else backend,
        )
    }

    suspend fun v2DeleteConversation(hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = "") {
        requestV2Json(HttpMethod.Delete, hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}", pinnedCertificateSha256 = pinnedCertificateSha256, allowNotFound = true)
    }

    internal suspend fun workerAccess(host: String, token: String, pin: String, retry: Boolean = false): List<WorkerAccess> {
        val response = json.decodeFromJsonElement<WorkerAccessList>(getV2Json(host, token, "verify/tokens", pin, retry = retry))
        val ids = hashSetOf<String>()
        check(response.ok && response.pairings.all { it.valid() && ids.add(it.id) })
        return response.pairings
    }

    internal suspend fun issueWorkerCode(
        host: String, token: String, pin: String, target: WorkerTarget,
    ): WorkerInvitation {
        require(target.name.isNotBlank())
        val deadline = System.currentTimeMillis() + 300_000L
        val body = buildJsonObject {
            put("pairing_method", "code_v1")
            put("runner_protocol", if (target.modelSource == "delegated") 3 else 2)
            put("model_source", target.modelSource)
            put("node_id", target.name)
            put("os", target.os)
            put("allowed_caps", JsonArray(listOf(JsonPrimitive(target.capability))))
        }
        return json.decodeFromJsonElement<WorkerIssue>(postV2Json(host, token, "verify/tokens", body, pin))
            .invitation(host, target, deadline)
    }

    internal suspend fun revokeWorker(host: String, token: String, pin: String, record: WorkerAccess) {
        require(record.valid())
        val path = "verify/tokens/" + record.id + "/revoke"
        val response = postV2Json(host, token, path, buildJsonObject {}, pin)
        check(json.decodeFromJsonElement<WorkerAccessReceipt>(response).ok)
    }

    internal suspend fun verifyNodes(host: String, token: String, pin: String, retry: Boolean = false): VerifyNodes =
        json.decodeFromJsonElement<VerifyNodes>(getV2Json(host, token, "verify/nodes", pin, retry = retry))
            .also { response ->
                check(response.ok && response.nodes.distinctBy { it.id }.size == response.nodes.size)
            }

    internal suspend fun verifyRuns(host: String, token: String, pin: String, owner: String, retry: Boolean = false): List<VerifyRunSummary> {
        if (owner.isBlank()) return emptyList()
        val id = encodeUrlSegment(owner)
        val response = json.decodeFromJsonElement<VerifyRuns>(getV2Json(host, token, "verify/runs?conversation_id=$id", pin, retry = retry))
        check(response.ok && response.runs.distinctBy { it.run.id }.size == response.runs.size &&
            response.runs.all { entry ->
                entry.run.belongsTo(owner) && entry.jobs.distinctBy { it.id }.size == entry.jobs.size &&
                    entry.jobs.all { it.runId == null || it.runId == entry.run.id } &&
                    entry.approvals.all { it.runId == entry.run.id }
            })
        return response.runs
    }

    internal suspend fun conversationProject(host: String, token: String, pin: String, owner: String): HostConversationProject {
        require(owner.isNotBlank() && owner != "." && owner != ".." && '/' !in owner && '\\' !in owner)
        val path = "chat/conversations/${encodeUrlSegment(owner)}/configuration?header_only=true"
        val header = requestV2Json(HttpMethod.Get, host, token, path, pinnedCertificateSha256 = pin, allowNotFound = true)
        if (header.isEmpty()) return HostConversationProject(owner)
        return json.decodeFromJsonElement<HostConversationProject>(header).also {
            check(sameVerifyOwner(it.conversationId, owner))
        }
    }

    internal suspend fun dispatchWorkerTask(
        host: String, token: String, pin: String, owner: String, task: WorkerTask,
    ): VerifyRunSummary {
        require(sameVerifyOwner(task.project.conversationId, owner))
        val body = task.request()
        val nodes = try {
            verifyNodes(host, token, pin)
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            throw WorkerTaskIssue("unavailable")
        }
        if (task.group !in VerifyDestination.options(nodes, task.forModel)) throw WorkerTaskIssue("targetsChanged")
        val current = try {
            conversationProject(host, token, pin, owner)
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            throw WorkerTaskIssue("projectUnavailable")
        }
        if (task.project != current) throw WorkerTaskIssue("projectChanged")
        currentCoroutineContext().ensureActive()
        val result = try {
            postV2Json(host, token, "verify/runs", body, pin)
        } catch (error: WebHostStatusException) {
            if (error.statusCode != 400 && error.statusCode != 409) throw error
            throw WorkerTaskIssue(when (val code = error.errorCode) {
                "dirty_workspace", "git_error", "untracked_file_too_large",
                "cross_platform_preflight_failed", "secret_blocked", "spawn_gate_rejected" -> "error.$code"
                else -> if (error.statusCode == 409) "stale" else "error.spawn_gate_rejected"
            })
        }
        return task.accepted(json.decodeFromJsonElement<WorkerTaskReceipt>(result))
    }

    internal suspend fun cancelVerifyRun(host: String, token: String, pin: String, owner: String, run: VerifyRun) {
        require(run.belongsTo(owner) && run.phase in setOf("VERIFYING", "FIXING"))
        require(run.id.isNotBlank() && run.id.all { it.isLetterOrDigit() || it == '-' || it == '_' })
        if (verifyRuns(host, token, pin, owner).none { it.run == run }) throw WorkerTaskIssue("stale")
        currentCoroutineContext().ensureActive()
        val body = buildJsonObject {
            put("conversation_id", run.conversationId)
            put("epoch", run.epoch)
            put("oid", run.snapshotOid)
            put("phase", run.phase)
        }
        val ack = json.decodeFromJsonElement<WorkerTaskReceipt>(
            postV2Json(host, token, "verify/runs/${run.id}/cancel", body, pin)
        )
        check(ack.ok && ack.run == run.copy(phase = "CANCELLED"))
    }

    internal suspend fun verifyDecision(
        host: String, token: String, pin: String, owner: String, run: VerifyRun, decision: VerifyDecision,
    ) {
        require(run.belongsTo(owner) && run.phase == "AWAITING_APPROVAL" && run.epoch in 1 until Int.MAX_VALUE)
        require(run.snapshotOid.isNotBlank() && run.id.isNotBlank() && run.id.all { it.isLetterOrDigit() || it == '-' || it == '_' })
        val body = buildJsonObject {
            put("epoch", run.epoch)
            put("oid", run.snapshotOid)
            put("action", decision.name)
            put("actor", "android-client")
        }
        val response = json.decodeFromJsonElement<VerifyReceipt>(
            postV2Json(host, token, "verify/runs/${run.id}/approve", body, pin)
        )
        val ack = response.approval
        check(response.ok && response.run.belongsTo(owner) && response.run.id == run.id &&
            response.run.snapshotOid == run.snapshotOid &&
            response.run.phase == (if (decision == VerifyDecision.APPROVE) "APPROVED" else "CODING") &&
            response.run.epoch == (if (decision == VerifyDecision.APPROVE) run.epoch else run.epoch + 1) &&
            ack.runId == run.id && ack.epoch == run.epoch && ack.expectedOid == run.snapshotOid && ack.action == decision.name)
    }

    suspend fun botContext(hostBaseUrl: String, token: String, id: String, pin: String): JsonObject =
        getV2Json(hostBaseUrl, token, "bots/context/latest?conversation_id=" + URLEncoder.encode(id, "UTF-8"), pin)

    suspend fun v2ListBots(hostBaseUrl: String, token: String, pinnedCertificateSha256: String = "", inComposer: Boolean = false): JsonObject =
        getV2Json(hostBaseUrl, token, if (inComposer) "bots?in_composer=1" else "bots", pinnedCertificateSha256)

    suspend fun v2CreateBotConversation(
        hostBaseUrl: String, token: String, botId: String, pinnedCertificateSha256: String = "",
        conversationId: UUID = UUID.randomUUID(),
    ): BotConversationReceipt {
        require(botId.isNotBlank() && botId != "." && botId != ".." && '/' !in botId && '\\' !in botId)
        val segment = encodeUrlSegment(botId)
        val result = postV2Json(
            hostBaseUrl, token, "bots/$segment/conversations",
            buildJsonObject { put("conversation_id", conversationId.toString()) }, pinnedCertificateSha256,
        )
        return json.decodeFromJsonElement<BotConversationReceipt>(result).also {
            check(it.conversationId == conversationId.toString() && it.bot.id == botId)
        }
    }

    private fun streamV2(
        hostBaseUrl: String, token: String, path: String, payload: JsonObject? = null,
        accept: String = "text/event-stream", extraHeaders: Map<String, String> = emptyMap(), pinnedCertificateSha256: String = "",
    ): Flow<SseEvent> {
        val url = webHostV2ApiUrl(hostBaseUrl, path)
        val useMobileCrypto = token.isNotBlank()
        val wireBodyJson = payload?.let { encodeWireBody(it, token) }
        val method = if (wireBodyJson != null) "POST" else "GET"
        val lease = handoffFor(hostBaseUrl, token, pinnedCertificateSha256, path)
        val headers = buildMap {
            put("X-Nola-Client", "android")
            lease?.let { put("X-Nola-Handoff-Key", it.key) }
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
        val stream = if (wireBodyJson != null) sseClient.stream(url, wireBodyJson, headers, cryptoToken, client)
        else sseClient.streamGet(url, headers, cryptoToken, client)
        return if (lease == null) stream else stream.onStart {
            if (handoff !== lease || !lease.valid()) throw WebHostStatusException(409, "handoff_expired")
        }
    }

    private fun streamV2Payload(hostBaseUrl: String, token: String, conversationId: String, payload: JsonObject, pinnedCertificateSha256: String): Flow<SseEvent> =
        streamV2(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/messages", payload,
            extraHeaders = mapOf("Accept-Language" to Locale.getDefault().toLanguageTag()), pinnedCertificateSha256 = pinnedCertificateSha256)

    fun v2StreamMessage(
        hostBaseUrl: String, token: String, conversationId: String, content: String, pinnedCertificateSha256: String = "",
        attachments: JsonArray? = null, modelId: String? = null, reasoningEffort: String? = null,
        permissionProfile: String? = null, selectedExperts: JsonArray? = null, deviceBridge: JsonObject? = null,
    ): Flow<SseEvent> = streamV2Payload(hostBaseUrl, token, conversationId, buildJsonObject {
        put("expert_dispatch", "main_agent")
        put("content", content)
        if (!attachments.isNullOrEmpty()) put("attachments", attachments)
        if (!modelId.isNullOrBlank()) put("modelId", modelId)
        if (!reasoningEffort.isNullOrBlank()) put("reasoningEffort", reasoningEffort)
        if (!permissionProfile.isNullOrBlank()) put("permissionProfile", permissionProfile)
        if (!selectedExperts.isNullOrEmpty()) put("selected_experts", selectedExperts)
        if (deviceBridge != null) put("device_bridge", deviceBridge)
    }, pinnedCertificateSha256)

    suspend fun v2CancelConversation(hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = ""): Boolean =
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/cancel",
            JsonObject(emptyMap()), pinnedCertificateSha256)["cancelled"] == JsonPrimitive(true)

    /** Stops a reply that the Host started by itself. Without [runId] it is the message that the Host is about to send. */
    internal suspend fun stopHostRun(host: WebAgentProvider.Config, id: String, runId: String?, borrowed: Boolean): Boolean {
        val path = "chat/conversations/${encodeUrlSegment(id)}/cancel"
        val lease = if (borrowed) requireNotNull(handoffFor(host.hostBaseUrl, host.token, host.pinnedCertificateSha256, path)) else null
        require((lease == null || host.expectedHostId == lease.host.expectedHostId) && runId?.isBlank() != true)
        val result = requestV2Json(HttpMethod.Post, host.hostBaseUrl, host.token, path, buildJsonObject {
            put("expected_host_id", host.expectedHostId)
            runId?.let { put("expected_run_id", it) }
        }, host.pinnedCertificateSha256, explicitLease = lease)
        return runId == null || result["cancelled"] == JsonPrimitive(true)
    }

    suspend fun parseDocumentAttachment(
        hostBaseUrl: String, token: String, filename: String, mimeType: String, base64Data: String, pinnedCertificateSha256: String = "",
    ): String? {
        val response = postV2Json(hostBaseUrl, token, "attachments/parse",
            buildJsonObject { put("filename", filename); put("mime_type", mimeType); put("data_base64", base64Data) }, pinnedCertificateSha256)
        if (response["extracted"]?.jsonPrimitive?.booleanOrNull == false) return null
        return response["text"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf { it.isNotEmpty() }
    }

    suspend fun v2RespondPermission(
        hostBaseUrl: String, token: String, conversationId: String, requestId: String, allow: Boolean, scope: String = "once", pinnedCertificateSha256: String = "",
    ): JsonObject = postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/permission",
        buildJsonObject { put("request_id", requestId); put("allow", allow); put("scope", scope) }, pinnedCertificateSha256)

    suspend fun v2RespondUserInput(
        hostBaseUrl: String, token: String, conversationId: String, requestId: String, answer: String?, pinnedCertificateSha256: String = "",
    ): JsonObject = postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/user-input",
        buildJsonObject { put("request_id", requestId); if (answer != null) put("answer", answer) }, pinnedCertificateSha256)

    suspend fun v2SubmitUiInteraction(hostBaseUrl: String, token: String, conversationId: String, interaction: JsonObject, pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/ui-interactions", interaction, pinnedCertificateSha256)

    suspend fun v2CompactConversation(hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/compact", JsonObject(emptyMap()), pinnedCertificateSha256)

    suspend fun v2BranchConversation(hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/branch", JsonObject(emptyMap()), pinnedCertificateSha256)

    suspend fun v2WorkspaceReview(hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = ""): JsonObject =
        getV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/workspace-review", pinnedCertificateSha256)

    suspend fun listWorkspaceDirectories(hostBaseUrl: String, token: String, path: String? = null, pinnedCertificateSha256: String = ""): HostWorkspaceDirectoryListing {
        val queryPath = if (path.isNullOrBlank()) "workspace/directories" else "workspace/directories?path=${URLEncoder.encode(path, Charsets.UTF_8.name())}"
        return parseHostWorkspaceDirectoryListing(getV2Json(hostBaseUrl, token, queryPath, pinnedCertificateSha256))
    }

    suspend fun updateConversationWorkspace(
        hostBaseUrl: String, token: String, conversationId: String, workspaceRoot: String,
        pinnedCertificateSha256: String = "", expectedHostId: String = "",
    ): Pair<String, Boolean> {
        val body = patchV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/workspace",
            buildJsonObject {
                put("workspace_root", workspaceRoot)
                if (expectedHostId.isNotBlank()) put("expected_host_id", expectedHostId)
            }, pinnedCertificateSha256)
        body.nonBlankString("conversation_id")?.let { check(sameVerifyOwner(it, conversationId)) }
        return checkNotNull(body.nonBlankString("workspace_root")) to (body["is_scratch_workspace"]?.jsonPrimitive?.booleanOrNull ?: false)
    }

    suspend fun executeSlashCommand(
        hostBaseUrl: String, token: String, conversationId: String?, input: String, locale: String,
        pinnedCertificateSha256: String,
    ): com.nola.data.local.AndroidApplicationRuntime.CoreSlashCommandResult {
        val response = postV2Json(hostBaseUrl, token, "chat/slash-commands/execute", buildJsonObject {
            if (!conversationId.isNullOrBlank()) put("conversation_id", conversationId)
            put("input", input)
            put("locale", locale)
        }, pinnedCertificateSha256)
        return NolaJson.Lenient.decodeFromJsonElement(
            com.nola.data.local.AndroidApplicationRuntime.CoreSlashCommandResult.serializer(), response,
        )
    }

    enum class QueueAction { Enqueue, EnqueueNow, Steer, Remove }

    suspend fun mutateQueue(
        hostBaseUrl: String, token: String, conversationId: String, action: QueueAction,
        value: String, pinnedCertificateSha256: String, expectedRunId: String? = null, hostSendsWith: String? = null,
    ): com.nola.data.local.ConversationQueueResponse {
        // The computer then sends the message when its turn comes, with this agent.
        fun JsonObjectBuilder.leaveToHost() = hostSendsWith?.let { put("host_send", true); put("execution_backend", it) }
        val path = "chat/conversations/${encodeUrlSegment(conversationId)}/queue"
        val result = when (action) {
            QueueAction.Enqueue, QueueAction.EnqueueNow -> postV2Json(hostBaseUrl, token, path,
                buildJsonObject {
                    put("content", value)
                    put("mode", if (action == QueueAction.EnqueueNow) "steer" else "queue")
                    if (action == QueueAction.EnqueueNow) expectedRunId?.let { put("expected_run_id", it) }
                    leaveToHost()
                }, pinnedCertificateSha256)
            QueueAction.Steer -> postV2Json(hostBaseUrl, token, "$path/${encodeUrlSegment(value)}/steer",
                buildJsonObject { expectedRunId?.let { put("expected_run_id", it) }; leaveToHost() }, pinnedCertificateSha256)
            QueueAction.Remove -> requestV2Json(HttpMethod.Delete, hostBaseUrl, token,
                "$path/${encodeUrlSegment(value)}", pinnedCertificateSha256 = pinnedCertificateSha256, readDeleteResult = true)
        }
        require(result["queued_messages"] is JsonArray)
        return ConversationRuntimeSnapshotDecoder.decodeQueueResponse(result)
    }

    suspend fun conversationPermissionMode(hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String): AndroidAgentPermissionMode {
        val control = getV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/runtime-state", pinnedCertificateSha256)
        return AndroidAgentPermissionMode.fromWireValue(checkNotNull(control.nonBlankString("permission_profile")))
    }

    suspend fun getConversationRuntimeSnapshot(hostBaseUrl: String, token: String, conversationId: String, pinnedCertificateSha256: String = ""): ConversationRuntimeSnapshot =
        ConversationRuntimeSnapshotDecoder.decode(conversationId, getV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/runtime-snapshot", pinnedCertificateSha256))

    suspend fun patchConversationRuntimeState(hostBaseUrl: String, token: String, conversationId: String, patch: ConversationControlPatch, pinnedCertificateSha256: String = ""): ConversationRuntimeSnapshot =
        ConversationRuntimeSnapshotDecoder.decode(conversationId, patchV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(conversationId)}/runtime-state", patch.toJsonObject(), pinnedCertificateSha256))

    suspend fun updateConversationModelOverride(hostBaseUrl: String, token: String, conversationId: String, modelOverride: String?, pinnedCertificateSha256: String = ""): ConversationRuntimeSnapshot {
        val normalized = modelOverride?.trim()?.takeIf { it.isNotEmpty() }
        val patch = if (normalized != null) ConversationControlPatch(modelOverride = normalized) else ConversationControlPatch(clearModelOverride = true)
        return patchConversationRuntimeState(hostBaseUrl, token, conversationId, patch, pinnedCertificateSha256)
    }

    suspend fun getExecutionBackendsUsage(hostBaseUrl: String, token: String, backendId: String? = null, refresh: Boolean = false, pinnedCertificateSha256: String = ""): List<ExecutionBackendUsageDto> {
        val params = buildList {
            backendId?.trim()?.takeIf { it.isNotEmpty() }?.let { add("backend_id=${encodeUrlSegment(it)}") }
            if (refresh) add("refresh=true")
        }
        val path = if (params.isEmpty()) "execution-backends/usage" else "execution-backends/usage?${params.joinToString("&")}"
        return NolaJson.Lenient.decodeFromJsonElement(ExecutionBackendsUsageResponseDto.serializer(), getV2Json(hostBaseUrl, token, path, pinnedCertificateSha256)).backends
    }

    private suspend inline fun runGitHubSkillRequest(fallbackMessage: String, block: () -> JsonObject): JsonObject {
        val body = try {
            block()
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (error: Exception) {
            val detail = (error as? WebHostStatusException)?.canonicalError?.userMessage?.takeIf { it.isNotBlank() }
                ?: extractGitHubSkillErrorMessage(error.message) ?: error.localizedMessage ?: fallbackMessage
            throw IllegalStateException(detail, error)
        }
        if (body["ok"]?.jsonPrimitive?.booleanOrNull == false) {
            val detail = body["message"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
                ?: body["error"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() } ?: fallbackMessage
            throw IllegalStateException(detail)
        }
        return body
    }

    suspend fun searchGitHubSkills(hostBaseUrl: String, token: String, query: String, limit: Int = 10, pinnedCertificateSha256: String = ""): List<GitHubSkillSearchItem> =
        parseGitHubSkillSearchResults(runGitHubSkillRequest("GitHub skill search failed") {
            getV2Json(hostBaseUrl, token, "skills/github/search?q=${URLEncoder.encode(query.trim(), Charsets.UTF_8.name())}&limit=${limit.coerceIn(1, 30)}", pinnedCertificateSha256)
        })

    suspend fun installGitHubSkill(hostBaseUrl: String, token: String, source: String, skillPath: String? = null, pinnedCertificateSha256: String = ""): GitHubSkillInstallResult =
        parseGitHubSkillInstallResult(runGitHubSkillRequest("GitHub skill install failed") {
            postV2Json(hostBaseUrl, token, "skills/github/install", buildJsonObject {
                put("source", source.trim())
                skillPath?.trim()?.takeIf { it.isNotEmpty() }?.let { put("skill_path", it) }
            }, pinnedCertificateSha256)
        })

    private fun extractConversationId(request: JsonObject): String {
        val identity = request["identity"] as? JsonObject
        return request.nonBlankString("conversation_id", "conversationId")
            ?: identity?.nonBlankString("conversation_id")
            ?: (identity?.get("owner") as? JsonObject)?.nonBlankString("conversation_id")
            ?: listOf("at", "through", "after", "seal").firstNotNullOfOrNull { key ->
                ((request[key] as? JsonObject)?.get("identity") as? JsonObject)?.nonBlankString("conversation_id")
            }
            ?: (((request["snapshot"] as? JsonObject)?.get("at") as? JsonObject)?.get("identity") as? JsonObject)?.nonBlankString("conversation_id")
            ?: ((((request["input"] as? JsonObject)?.get("interaction") as? JsonObject)?.get("identity") as? JsonObject)?.get("owner") as? JsonObject)?.nonBlankString("conversation_id")
            ?: ""
    }

    suspend fun goalControl(hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(extractConversationId(request))}/goal", request, pinnedCertificateSha256)

    suspend fun controlDispatch(
        hostBaseUrl: String, token: String, action: String, id: String, prompt: String?, pinnedCertificateSha256: String = "",
    ): JsonObject {
        val target = encodeUrlSegment(id)
        if (action == "diff") return getV2Json(hostBaseUrl, token, "orchestration/work/$target/diff", pinnedCertificateSha256)
        val path = when (action) {
            "cancel" -> "runs/$target/cancel"
            "continue" -> "work/$target/followup"
            else -> "work/$target/$action"
        }
        return postV2Json(hostBaseUrl, token, "orchestration/$path", buildJsonObject {
            put("locale", Locale.getDefault().toLanguageTag())
            prompt?.let { put("prompt", it) }
        }, pinnedCertificateSha256)
    }

    suspend fun conversationProgress(hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject {
        val convId = extractConversationId(request)
        val expectedHostId = request.nonBlankString("expected_host_id")
        val queryParts = buildList {
            if (expectedHostId != null) add("expected_host_id=${URLEncoder.encode(expectedHostId, "UTF-8")}")
            if (convId.isNotBlank()) add("conversation_id=${encodeUrlSegment(convId)}")
        }
        val querySuffix = if (queryParts.isEmpty()) "" else "?${queryParts.joinToString("&")}"
        return postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(convId)}/progress$querySuffix", request, pinnedCertificateSha256)
    }

    suspend fun submissionFrontier(hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(extractConversationId(request))}/configuration", request, pinnedCertificateSha256)

    suspend fun permissionConfiguration(hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(extractConversationId(request))}/configuration", request, pinnedCertificateSha256)

    suspend fun auxiliaryCommand(hostBaseUrl: String, token: String, action: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject {
        require(action in setOf("prepare", "admit", "invoke", "inspect", "cancel"))
        return postV2Json(hostBaseUrl, token, "auxiliary/$action", request, pinnedCertificateSha256)
    }

    suspend fun agentRoomCommand(hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "agent-rooms", request, pinnedCertificateSha256)

    suspend fun generativeUi(hostBaseUrl: String, token: String, operation: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject {
        val suffix = requireNotNull(GENERATIVE_UI_PATHS[operation]) { "Unsupported generative UI operation: $operation" }
        return postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(extractConversationId(request))}/$suffix", request, pinnedCertificateSha256)
    }

    suspend fun readAssistantJournal(hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject {
        val convId = extractConversationId(request)
        val payload = if (convId.isNotBlank() && !request.containsKey("conversation_id")) JsonObject(request + ("conversation_id" to JsonPrimitive(convId))) else request
        return postV2Json(hostBaseUrl, token, "chat/conversations", payload, pinnedCertificateSha256)
    }

    suspend fun observeRemoteConversation(hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(extractConversationId(request))}/observe", request, pinnedCertificateSha256)

    fun resumeRemoteConversation(hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = ""): Flow<SseEvent> {
        val convId = extractConversationId(request)
        require(convId.isNotBlank()) { "Missing conversation_id for remote conversation resume" }
        val queryParts = listOf("expected_host_id", "client_id", "expected_run_id", "assistant_message_id")
            .mapNotNull { key -> request.nonBlankString(key)?.let { "$key=${URLEncoder.encode(it, "UTF-8")}" } }
        val querySuffix = if (queryParts.isEmpty()) "" else "?${queryParts.joinToString("&")}"
        return streamV2(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(convId)}/observe$querySuffix",
            accept = "text/event-stream, application/json", pinnedCertificateSha256 = pinnedCertificateSha256)
    }

    suspend fun requestWebManagementUrl(hostBaseUrl: String, token: String, target: String = "/settings#channels", pinnedCertificateSha256: String = ""): String {
        val handoffTarget = runCatching {
            val response = postV2Json(hostBaseUrl, token, "web-handoff", buildJsonObject { put("target", target) }, pinnedCertificateSha256)
            response.nonBlankString("url", "path")
        }.getOrNull()
        return webHostControlPlaneUrl(hostBaseUrl, handoffTarget ?: target)
            ?: webHostControlPlaneUrl(hostBaseUrl, target)
            ?: error("Web Agent Host returned an invalid management URL")
    }

    suspend fun getAgentSettings(
        hostBaseUrl: String, token: String, pinnedCertificateSha256: String = "", modelsOnly: Boolean = false, retry: Boolean = false,
    ): AgentSettingsResponse {
        var verifiedTransport: VerifiedHostTransport? = null
        val path = if (modelsOnly) "agent/settings?view=models" else "agent/settings"
        val body = getV2Json(hostBaseUrl, token, path, pinnedCertificateSha256,
            client = httpClientFactory.clientFor(hostBaseUrl, pinnedCertificateSha256), onRoute = { verifiedTransport = it }, retry = retry)
        return json.decodeFromJsonElement<AgentSettingsResponse>(body).copy(verifiedTransport = verifiedTransport)
    }

    private fun routingFromResponse(response: JsonObject): SubagentRoutingConfig =
        checkNotNull(response["llm"] as? JsonObject).let { SubagentRoutingConfig.fromJsonObject(it).withMediaModels(it["media_models"] as? JsonObject) }

    suspend fun getSubagentRoutingConfig(hostBaseUrl: String, token: String, pinnedCertificateSha256: String = ""): SubagentRoutingConfig =
        routingFromResponse(getV2Json(
            hostBaseUrl, token, "models", pinnedCertificateSha256,
            client = httpClientFactory.clientFor(hostBaseUrl, pinnedCertificateSha256),
        ))

    suspend fun patchSubagentRoutingConfig(
        hostBaseUrl: String, token: String, previous: SubagentRoutingConfig, config: SubagentRoutingConfig,
        pinnedCertificateSha256: String = "",
    ): SubagentRoutingConfig {
        val changes = config.hostChangesFrom(previous)
        if (changes.isEmpty()) return getSubagentRoutingConfig(hostBaseUrl, token, pinnedCertificateSha256)
        return routingFromResponse(postV2Json(hostBaseUrl, token, "models/config", changes, pinnedCertificateSha256))
    }

    suspend fun submitAgentPermissionDecision(hostBaseUrl: String, token: String, payload: Map<String, Any>, pinnedCertificateSha256: String = "") {
        val convId = payload["session_id"]?.toString() ?: payload["conversation_id"]?.toString() ?: "default"
        val reqId = payload["request_id"]?.toString() ?: payload["id"]?.toString() ?: ""
        val resolution = payload["resolution"] as? Map<*, *>
        if (resolution?.get("type") == "intervention") throw WebHostStatusException(422, "unsupported_intervention")
        val decisionStr = payload["decision"]?.toString()?.lowercase() ?: resolution?.get("decision")?.toString()?.lowercase()
        val allow = (payload["allow"] as? Boolean) ?: (payload["approved"] as? Boolean)
            ?: (decisionStr in setOf("allow", "approve", "allow_once", "allow_conversation", "allow_always"))
        val scope = payload["scope"]?.toString()?.takeIf { it.isNotBlank() } ?: when {
            decisionStr == "allow_always" -> "always"
            decisionStr == "allow_conversation" || payload["remember_for_conversation"] == true -> "session"
            else -> "once"
        }
        v2RespondPermission(hostBaseUrl, token, convId, reqId, allow, scope, pinnedCertificateSha256)
    }

    suspend fun cancelAdmittedRemoteSubmission(hostBaseUrl: String, token: String, identity: RemoteSubmissionIdentity, pinnedCertificateSha256: String = ""): Boolean {
        identity.validate()
        return postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(identity.conversationId)}/cancel",
            buildJsonObject { put("identity", identity.wire()) }, pinnedCertificateSha256)["cancelled"] == JsonPrimitive(true)
    }

    suspend fun submitAgentDeviceToolResult(hostBaseUrl: String, token: String, payload: Map<String, Any>, pinnedCertificateSha256: String = "") {
        val convId = payload["session_id"]?.toString()?.takeIf { it.isNotBlank() } ?: payload["conversation_id"]?.toString().orEmpty()
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(convId)}/device-tool", MobileCrypto.payloadJsonObject(payload), pinnedCertificateSha256)
    }

    private fun normalizedTaskPayload(request: JsonObject, receiptOnly: Boolean, includeMessageId: Boolean): Pair<String, JsonObject> {
        val convId = extractConversationId(request)
        val taskId = request.nonBlankString("task_id", "taskId")
        val hostId = request.nonBlankString("expected_host_id", "hostId")
        val parentRunId = request.nonBlankString("parent_run_id", "parentRunId")
        val messageId = if (includeMessageId) request.nonBlankString("message_id", "messageId") else null
        return convId to buildJsonObject {
            request.forEach { (k, v) -> put(k, v) }
            put("receipt_only", receiptOnly)
            put("receiptOnly", receiptOnly)
            if (convId.isNotBlank() && "conversation_id" !in request) put("conversation_id", convId)
            if (hostId != null && "expected_host_id" !in request) put("expected_host_id", hostId)
            if (taskId != null && "task_id" !in request) put("task_id", taskId)
            if (parentRunId != null && "parent_run_id" !in request) put("parent_run_id", parentRunId)
            if (messageId != null && "message_id" !in request) put("message_id", messageId)
        }
    }

    suspend fun taskCancellationCommand(hostBaseUrl: String, token: String, request: JsonObject, receiptOnly: Boolean, pinnedCertificateSha256: String = ""): JsonObject {
        val (convId, payload) = normalizedTaskPayload(request, receiptOnly, includeMessageId = false)
        val taskId = request.nonBlankString("taskId", "task_id")
        val path = if (taskId != null) "chat/conversations/${encodeUrlSegment(convId)}/tasks/${encodeUrlSegment(taskId)}/stop" else "chat/conversations/${encodeUrlSegment(convId)}/cancel"
        return postV2Json(hostBaseUrl, token, path, payload, pinnedCertificateSha256)
    }

    suspend fun taskGuidanceCommand(hostBaseUrl: String, token: String, request: JsonObject, receiptOnly: Boolean, pinnedCertificateSha256: String = ""): JsonObject {
        val (convId, payload) = normalizedTaskPayload(request, receiptOnly, includeMessageId = true)
        return postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(convId)}/messages", payload, pinnedCertificateSha256)
    }

    fun streamAgentTaskEvents(
        hostBaseUrl: String, token: String, conversationId: String, afterCursor: Long, pinnedCertificateSha256: String = "",
        expectedHostId: String = "", expectedSourceStoreEpoch: String? = null,
    ): Flow<SseEvent> {
        val path = buildString {
            append("chat/conversations/").append(encodeUrlSegment(conversationId))
            append("/tasks/events?afterCursor=").append(afterCursor.coerceAtLeast(0L))
            append("&locale=").append(encodeUrlSegment(Locale.getDefault().toLanguageTag()))
            if (expectedHostId.isNotBlank()) append("&expected_host_id=").append(encodeUrlSegment(expectedHostId))
            if (expectedSourceStoreEpoch != null) {
                require(expectedHostId.isNotBlank())
                append("&expected_source_store_epoch=").append(encodeUrlSegment(expectedSourceStoreEpoch))
            }
        }
        return streamV2(hostBaseUrl, token, path, pinnedCertificateSha256 = pinnedCertificateSha256)
    }

    suspend fun remoteSubmission(hostBaseUrl: String, token: String, request: JsonObject, pinnedCertificateSha256: String = ""): JsonObject =
        postV2Json(hostBaseUrl, token, "chat/conversations/${encodeUrlSegment(extractConversationId(request))}", request, pinnedCertificateSha256)

    fun streamBoundAgentRequest(hostBaseUrl: String, token: String, submission: FrozenRemoteSubmission, pinnedCertificateSha256: String = ""): Flow<SseEvent> =
        streamV2Payload(hostBaseUrl, token, submission.identity.conversationId, submission.wireRequest(), pinnedCertificateSha256)

    suspend fun fetchArtifactBytes(hostBaseUrl: String, token: String, pathOrUrl: String, pinnedCertificateSha256: String? = null): ByteArray {
        val trimmed = pathOrUrl.trim()
        require(trimmed.isNotEmpty()) { "Artifact path or URL is blank" }
        val url = if (trimmed.startsWith("http://", ignoreCase = true) || trimmed.startsWith("https://", ignoreCase = true)) trimmed
        else {
            val base = normalizeWebHostBaseUrl(hostBaseUrl)
            require(base.isNotBlank()) { "Web Host base URL is blank" }
            if (trimmed.startsWith("/")) "$base$trimmed" else "$base/$trimmed"
        }
        val maxBytes = 20 * 1024 * 1024
        return httpClientFactory.clientFor(hostBaseUrl, pinnedCertificateSha256.orEmpty()).prepareGet(url) {
            header("X-Nola-Client", "android")
            header("Accept", "image/*, */*")
            if (token.isNotBlank()) {
                header("Authorization", "Bearer $token")
                mobileAuthHeaders(token, "GET", url, body = "").forEach { (k, v) -> header(k, v) }
            }
        }.execute { response ->
            val status = response.status.value
            if (status !in 200..299) throw WebHostStatusException(statusCode = status)
            val bytes = response.bodyAsChannel().readRemaining(maxBytes.toLong() + 1).readBytes()
            require(bytes.size <= maxBytes) { "Artifact response exceeds 20 MB limit" }
            bytes
        }
    }

    suspend fun downloadArtifactToFile(
        hostBaseUrl: String,
        token: String,
        pathOrUrl: String,
        destination: java.io.File,
        pinnedCertificateSha256: String? = null,
    ): java.io.File {
        val trimmed = pathOrUrl.trim()
        require(trimmed.isNotEmpty()) { "Artifact path or URL is blank" }
        val url = if (trimmed.startsWith("http://", ignoreCase = true) || trimmed.startsWith("https://", ignoreCase = true)) trimmed
        else {
            val base = normalizeWebHostBaseUrl(hostBaseUrl)
            require(base.isNotBlank()) { "Web Host base URL is blank" }
            if (trimmed.startsWith("/")) "$base$trimmed" else "$base/$trimmed"
        }
        val maxBytes = 256L * 1024L * 1024L
        destination.parentFile?.mkdirs()
        val tempFile = java.io.File.createTempFile("artifact-", ".part", destination.parentFile)
        return httpClientFactory.clientFor(hostBaseUrl, pinnedCertificateSha256.orEmpty()).prepareGet(url) {
            header("X-Nola-Client", "android")
            header("Accept", "video/*, image/*, */*")
            if (token.isNotBlank()) {
                header("Authorization", "Bearer $token")
                mobileAuthHeaders(token, "GET", url, body = "").forEach { (k, v) -> header(k, v) }
            }
        }.execute { response ->
            val status = response.status.value
            if (status !in 200..299) throw WebHostStatusException(statusCode = status)
            val channel = response.bodyAsChannel()
            var total = 0L
            val buffer = ByteArray(64 * 1024)
            try {
                tempFile.outputStream().use { out ->
                    while (!channel.isClosedForRead) {
                        val n = channel.readAvailable(buffer, 0, buffer.size)
                        if (n < 0) break
                        if (n == 0) continue
                        total += n
                        require(total <= maxBytes) { "Artifact response exceeds 256 MB limit" }
                        out.write(buffer, 0, n)
                    }
                    out.flush()
                }
                check(tempFile.renameTo(destination)) { "Atomic rename of artifact cache file failed" }
                destination
            } finally {
                if (tempFile.exists()) tempFile.delete()
            }
        }
    }
}

private fun JsonObject.imageUrlPartUrl(): String? {
    val type = (this["type"] as? JsonPrimitive)?.contentOrNull
    if (type != "image_url" && this["image_url"] == null) return null
    return ((this["image_url"] as? JsonObject)?.get("url") as? JsonPrimitive)?.contentOrNull
        ?: (this["url"] as? JsonPrimitive)?.contentOrNull
}

internal fun prepareBoundAgentStreamPayload(req: JsonObject): JsonObject {
    val messages = req["messages"] as? JsonArray
    val lastUserMessage = messages?.lastOrNull { ((it as? JsonObject)?.get("role") as? JsonPrimitive)?.contentOrNull == "user" } as? JsonObject
        ?: (messages?.lastOrNull() as? JsonObject)

    val contentElement = lastUserMessage?.get("content")
    val extractedText = when (contentElement) {
        is JsonPrimitive -> contentElement.contentOrNull.orEmpty()
        is JsonArray -> contentElement.mapNotNull { (it as? JsonObject)?.nonBlankString("text", "content") }.joinToString("\n")
        else -> ""
    }
    val prompt = extractedText.ifEmpty { req.nonBlankString("content", "prompt") ?: "" }

    val seenDataUrls = mutableSetOf<String>()
    val mergedAttachments = buildList<JsonElement> {
        fun addAttachment(element: JsonElement) {
            val dataUrl = (element as? JsonObject)?.nonBlankString("dataUrl", "data_url")
            if (dataUrl != null && !seenDataUrls.add(dataUrl)) return
            add(element)
        }
        (req["attachments"] as? JsonArray)?.forEach(::addAttachment)
        (lastUserMessage?.get("attachments") as? JsonArray)?.forEach(::addAttachment)
        if (contentElement is JsonArray) {
            var imageIndex = 0
            for (part in contentElement) {
                val obj = part as? JsonObject ?: continue
                val url = obj.imageUrlPartUrl()?.takeIf { it.isNotBlank() } ?: continue
                if (!seenDataUrls.add(url)) continue
                imageIndex++
                val mimeType = if (url.startsWith("data:")) url.removePrefix("data:").substringBefore(';').substringBefore(',').trim().takeIf { it.isNotEmpty() } else null
                val ext = mimeType?.substringAfter('/')?.substringBefore('+')?.takeIf { it.isNotBlank() } ?: "png"
                val name = obj.nonBlankString("name") ?: (obj["image_url"] as? JsonObject)?.nonBlankString("name") ?: "image-$imageIndex.$ext"
                add(buildJsonObject {
                    put("name", name)
                    put("dataUrl", url)
                    if (mimeType != null) put("mimeType", mimeType)
                })
            }
        }
    }

    // Strip duplicated inline base64 data:image/... image_url parts from messages so images
    // are only transmitted once via payload["attachments"] (avoids 2x wire bloat / HTTP 413).
    val sanitizedMessages = messages?.let { msgArray ->
        JsonArray(msgArray.map { element ->
            val msgObj = element as? JsonObject ?: return@map element
            val msgContent = msgObj["content"]
            val hasDuplicateAttachments = msgObj === lastUserMessage && msgObj.containsKey("attachments")
            val strippedContent: JsonElement? = if (msgContent is JsonArray) {
                var removedAny = false
                val kept = msgContent.filter { part ->
                    val partUrl = (part as? JsonObject)?.imageUrlPartUrl() ?: return@filter true
                    val isExtracted = partUrl.startsWith("data:", ignoreCase = true) || partUrl in seenDataUrls
                    if (isExtracted) { removedAny = true; false } else true
                }
                if (!removedAny) null else if (kept.isEmpty()) JsonPrimitive("") else JsonArray(kept)
            } else null

            if (strippedContent == null && !hasDuplicateAttachments) msgObj else buildJsonObject {
                msgObj.forEach { (key, value) ->
                    when {
                        key == "content" && strippedContent != null -> put(key, strippedContent)
                        key == "attachments" && hasDuplicateAttachments -> Unit
                        else -> put(key, value)
                    }
                }
            }
        })
    }

    val modelIntent = req["model_intent"] as? JsonObject
    val modelId = req.nonBlankString("modelId", "model_id") ?: modelIntent?.nonBlankString("profile_id", "model_id", "modelId")
    val reasoningEffort = req.nonBlankString("reasoningEffort", "reasoning_effort")
    val permissionProfile = req.nonBlankString("permissionProfile", "permission_profile")
    val selectedExperts = req["selected_experts"] as? JsonArray
    val deviceBridge = req["device_bridge"] as? JsonObject

    return buildJsonObject {
        req.forEach { (key, value) -> put(key, value) }
        put("content", prompt)
        if (!sanitizedMessages.isNullOrEmpty()) put("messages", sanitizedMessages)
        if (mergedAttachments.isNotEmpty()) put("attachments", JsonArray(mergedAttachments))
        modelId?.let { put("modelId", it) }
        reasoningEffort?.let { put("reasoningEffort", it) }
        permissionProfile?.let { put("permissionProfile", it) }
        if (!selectedExperts.isNullOrEmpty()) put("selected_experts", selectedExperts)
        deviceBridge?.let { put("device_bridge", it) }
        modelIntent?.let { put("model_intent", it) }
    }
}

class WebHostStatusException(
    val statusCode: Int,
    val errorCode: String? = null,
    val verificationRoute: VerifiedHostTransport? = null,
    val canonicalError: CanonicalError? = null,
) : IllegalStateException(
    canonicalError?.userMessage?.takeIf { it.isNotBlank() }
        ?: ("Web Host request failed ($statusCode)" + (errorCode?.let { ": $it" } ?: ""))
)

private val WEB_HOST_ERROR_CODE_REGEX = Regex("[a-z][a-z0-9_]{0,95}")
private val URL_API_MOBILE_SUFFIX_REGEX = Regex("/api/mobile(?:/.*)?$", RegexOption.IGNORE_CASE)
private val URL_API_SUFFIX_REGEX = Regex("/api(?:/.*)?$", RegexOption.IGNORE_CASE)
private val URL_VERSION_SUFFIX_REGEX = Regex("/v\\d+(?:/.*)?$", RegexOption.IGNORE_CASE)

internal fun boundedWebHostErrorCode(error: JsonObject): String? =
    error.nonBlankString("code", "error")?.takeIf { it.matches(WEB_HOST_ERROR_CODE_REGEX) }

/** Shared production control transport; a 4xx is never a successful absence. */
internal suspend fun postEncryptedWebHostRequest(
    client: HttpClient, url: String, token: String, request: JsonObject,
    maximumRequestBytes: Int = 64 * 1024, maximumResponseBytes: Int = 16 * 1024 * 1024,
): JsonObject {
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
            var canonicalError: CanonicalError? = null
            val code = try {
                val errorBytes = response.bodyAsChannel().readRemaining(16_385).readBytes()
                require(errorBytes.size <= 16_384)
                val error = MobileCrypto.decryptJsonObject(Json.decodeFromString<EncryptedEnvelope>(errorBytes.decodeToString(throwOnInvalidSequence = true)), token)
                canonicalError = CanonicalErrorParser.parseFromJsonObject(error, response.status.value)
                boundedWebHostErrorCode(error) ?: canonicalError?.code
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) { null }
            throw WebHostStatusException(response.status.value, code, canonicalError = canonicalError)
        }
        val bytes = response.bodyAsChannel().readRemaining(maximumResponseBytes.toLong() + 1).readBytes()
        require(bytes.size <= maximumResponseBytes) { "Web Host response exceeds byte limit" }
        MobileCrypto.decryptJsonObject(Json.decodeFromString<EncryptedEnvelope>(bytes.decodeToString(throwOnInvalidSequence = true)), token)
    }
}

internal fun mobileAuthHeaders(
    token: String, method: String, url: String,
    timestamp: Long = System.currentTimeMillis() / 1_000L,
    nonce: String = UUID.randomUUID().toString().lowercase(),
    body: String = "",
): Map<String, String> {
    val bodyDigest = MessageDigest.getInstance("SHA-256").digest(body.toByteArray(Charsets.UTF_8)).joinToString("") { "%02x".format(it.toInt() and 0xff) }
    return mapOf(
        "X-Nola-Mobile-Timestamp" to timestamp.toString(),
        "X-Nola-Mobile-Nonce" to nonce,
        "X-Nola-Mobile-Body-SHA256" to bodyDigest,
        "X-Nola-Mobile-Auth" to mobileAuthProof(token, method, url, timestamp, nonce, bodyDigest),
    )
}

/** Match a frozen credential without consuming/re-serializing the HTTP body. */
internal fun mobileAuthProof(token: String, method: String, url: String, timestamp: Long, nonce: String, bodyDigest: String): String {
    val path = runCatching { URI(url).rawPath + (URI(url).rawQuery?.let { "?$it" } ?: "") }.getOrDefault("/")
    val message = "v1\n${method.trim().uppercase()}\n$path\n$timestamp\n${nonce.trim()}\n$bodyDigest"
    val mac = Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(token.toByteArray(Charsets.UTF_8), "HmacSHA256")) }
    return Base64.getUrlEncoder().withoutPadding().encodeToString(mac.doFinal(message.toByteArray(Charsets.UTF_8)))
}

internal fun normalizeWebHostBaseUrl(raw: String): String {
    var value = raw.trim()
    if (value.isBlank()) return ""
    if (!value.startsWith("http://", ignoreCase = true) && !value.startsWith("https://", ignoreCase = true)) value = "http://$value"
    return value.substringBefore('#').substringBefore('?').trimEnd('/')
        .replace(URL_API_MOBILE_SUFFIX_REGEX, "").replace(URL_API_SUFFIX_REGEX, "").replace(URL_VERSION_SUFFIX_REGEX, "").trimEnd('/')
}

internal fun isLocalOrPrivateWebHost(raw: String): Boolean {
    val uri = runCatching { URI(normalizeWebHostBaseUrl(raw)) }.getOrNull() ?: return false
    if (uri.userInfo != null) return false
    val host = uri.host?.trim()?.trim('[', ']')?.lowercase().orEmpty()
    if (host.isEmpty()) return false
    if (host == "localhost" || host == "localhost.localdomain" || host.endsWith(".localhost") || host.endsWith(".local") || host.endsWith(".ts.net")) return true
    if (host == "::1" || host == "0:0:0:0:0:0:0:1") return true
    if (host.contains(':')) {
        val firstGroup = host.substringBefore(':').toIntOrNull(16) ?: return false
        return firstGroup in 0xfc00..0xfdff || firstGroup in 0xfe80..0xfebf
    }
    val parts = host.split('.').mapNotNull(String::toIntOrNull)
    if (parts.size != 4 || parts.any { it !in 0..255 }) return false
    return parts[0] == 10 || parts[0] == 127 || (parts[0] == 100 && parts[1] in 64..127) ||
        (parts[0] == 172 && parts[1] in 16..31) ||
        (parts[0] == 192 && parts[1] == 168) || (parts[0] == 169 && parts[1] == 254)
}

internal fun isAllowedWebHostTransport(raw: String): Boolean {
    val uri = runCatching { URI(normalizeWebHostBaseUrl(raw)) }.getOrNull() ?: return false
    if (uri.userInfo != null) return false
    return when (uri.scheme?.lowercase()) {
        "https" -> !uri.host.isNullOrBlank()
        "http" -> isLocalOrPrivateWebHost(raw)
        else -> false
    }
}

internal fun webHostV2ApiUrl(hostBaseUrl: String, path: String): String =
    "${normalizeWebHostBaseUrl(hostBaseUrl)}/api/mobile/${path.trimStart('/')}"

internal fun webHostControlPlaneUrl(hostBaseUrl: String, path: String): String? {
    val base = runCatching { URI(normalizeWebHostBaseUrl(hostBaseUrl)) }.getOrNull() ?: return null
    val scheme = base.scheme ?: return null
    val host = base.host ?: return null
    val requested = runCatching { URI(path.trim()) }.getOrNull()
    if (requested?.isAbsolute == true) return requested.takeIf { it.scheme == "http" || it.scheme == "https" }?.toString()
    val cleanPath = requested?.path.orEmpty().trimStart('/').ifEmpty { "settings" }
    return runCatching { URI(scheme, null, host, base.port, "/$cleanPath", requested?.query, requested?.fragment).toString() }.getOrNull()
}

private fun JsonObject.nonBlankString(vararg keys: String): String? =
    keys.firstNotNullOfOrNull { (this[it] as? JsonPrimitive)?.takeIf { p -> p.isString }?.content?.takeIf { s -> s.isNotBlank() } }

internal fun encodeUrlSegment(value: String): String {
    require(value.isNotBlank() && value != "." && value != ".." && value.none(Char::isISOControl))
    return URLEncoder.encode(value, Charsets.UTF_8.name()).replace("+", "%20").replace("*", "%2A").replace("%7E", "~")
}

internal fun buildWebHostAgentRequestBody(
    messages: List<JsonObject>,
    conversationId: String?,
    allowLocalDevTools: Boolean,
    maxIterations: Int,
    timezone: String,
    language: String,
    agentMode: Boolean,
    responseStyle: String,
    customSystemPrompt: String,
    nativeAppHostId: String,
    expectedHostId: String = "",
    clientId: String = "",
    deviceBridge: JsonObject? = null,
    executionBackend: String? = "nola",
    submissionId: String? = null,
    queuedUserCommandId: String? = null,
    queuedMessageId: String? = null,
): Map<String, Any?> = buildMap {
    submissionId?.let {
        require(it.isNotBlank() && !conversationId.isNullOrBlank())
        put("submission_id", it); put("user_message_id", it); put("assistant_message_id", "$it:assistant")
    }
    queuedMessageId?.let {
        require(it.isNotBlank() && !submissionId.isNullOrBlank() && queuedUserCommandId == null)
        put("queued_message_id", it)
    }
    queuedUserCommandId?.let {
        require(it == submissionId && it.isNotEmpty() && it.toByteArray(Charsets.UTF_8).size <= 128 &&
            it.trim() == it && it.none(Char::isISOControl)) { "Invalid queued UI command identity" }
        require(executionBackend == null || executionBackend == "nola")
        put("queued_user_command_id", it)
        put("user_message_id", "ui:$it:user")
    }
    fun putIfNotBlank(key: String, value: String) { if (value.isNotBlank()) put(key, value) }
    put("messages", messages)
    put("allow_local_dev_tools", allowLocalDevTools)
    put("max_iterations", maxIterations)
    put("timezone", timezone)
    putIfNotBlank("language", language)
    put("agent_mode", agentMode)
    putIfNotBlank("response_style", responseStyle)
    putIfNotBlank("custom_system_prompt", customSystemPrompt)
    putIfNotBlank("native_app_host_id", nativeAppHostId)
    if (!conversationId.isNullOrEmpty()) put("conversationId", conversationId)
    putIfNotBlank("expected_host_id", expectedHostId)
    putIfNotBlank("client_id", clientId)
    deviceBridge?.let { put("device_bridge", it) }
    executionBackend?.let { put("execution_backend", it.ifBlank { "nola" }) }
}

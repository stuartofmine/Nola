// SPDX-License-Identifier: AGPL-3.0-only
package com.nola

import com.nola.core.AndroidAgentPermissionMode
import com.nola.domain.model.ConversationShelf
import com.nola.core.NolaJson
import com.nola.ui.components.BuiltinToolNames
import com.nola.ui.screen.chat.commandPreview
import java.util.Locale
import com.nola.data.local.AndroidJournalPresentation
import com.nola.data.local.ConversationControlPatch
import com.nola.data.local.ConversationRuntimeSnapshotDecoder
import com.nola.data.remote.api.WebHostApiService
import com.nola.data.remote.api.HandoffLease
import com.nola.llm.provider.WebAgentProvider
import com.nola.data.remote.api.WebHostStatusException
import com.nola.data.remote.api.FrozenRemoteSubmission
import com.nola.data.remote.api.RemoteSubmissionPhase
import com.nola.data.remote.api.buildWebHostAgentRequestBody
import com.nola.data.remote.api.decodeRemoteSubmissionReceipt
import com.nola.data.remote.api.preparePairedSubmission
import com.nola.data.remote.dto.VerifyDecision
import com.nola.data.remote.dto.VerifyDestination
import com.nola.data.remote.dto.WorkerTask
import com.nola.data.remote.dto.WorkerTaskIssue
import com.nola.data.remote.api.WebHostHttpClientFactory
import com.nola.data.remote.api.mobileAuthHeaders
import com.nola.data.remote.dto.AgentSettingsResponse
import com.nola.data.remote.dto.ExecutionBackendsUsageResponseDto
import com.nola.data.remote.mobile_crypto.EncryptedEnvelope
import com.nola.data.remote.mobile_crypto.MobileCrypto
import com.nola.data.remote.sse.SseClient
import com.nola.data.remote.sse.SseStatusException
import com.nola.data.remote.sse.SseEvent
import com.nola.data.remote.sse.decodeSsePayload
import com.nola.domain.model.ChatRole
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.projection.ConversationProjectionV1Decoder
import io.ktor.client.HttpClient
import io.ktor.client.engine.cio.CIO
import io.ktor.client.plugins.HttpTimeout
import io.ktor.client.request.header
import io.ktor.client.request.request
import io.ktor.client.request.setBody
import io.ktor.client.statement.bodyAsText
import io.ktor.http.ContentType
import io.ktor.http.HttpMethod
import io.ktor.http.content.TextContent
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray
import kotlinx.serialization.json.putJsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean

private fun liveHttpClient(): HttpClient = HttpClient(CIO) {
    install(HttpTimeout) {
        requestTimeoutMillis = 60_000
        connectTimeoutMillis = 15_000
        socketTimeoutMillis = 60_000
    }
}

private suspend fun WebHostApiService.prepareQueuedTurn(
    host: String, token: String, hostId: String, conversation: String, itemId: String, text: String,
    agentMode: Boolean, handoff: Boolean = false,
): FrozenRemoteSubmission {
    val request = buildWebHostAgentRequestBody(
        messages = listOf(buildJsonObject { put("role", "user"); put("content", text) }),
        conversationId = conversation, allowLocalDevTools = false, maxIterations = 0, timezone = "UTC",
        language = "zh-Hans", agentMode = agentMode, responseStyle = "casual", customSystemPrompt = "",
        nativeAppHostId = "", expectedHostId = hostId, clientId = "android-e2e",
        submissionId = UUID.randomUUID().toString(), queuedMessageId = itemId,
    )
    return preparePairedSubmission(MobileCrypto.payloadJsonObject(request), handoff = handoff) {
        remoteSubmission(host, token, it)
    }
}

private suspend fun verifyRealHandoff(
    whileHeld: suspend (WebHostApiService, String, WebAgentProvider.Config) -> Unit,
) = kotlinx.coroutines.coroutineScope {
    val host = requireNotNull(System.getenv("NOLA_REAL_E2E_HOST_URL"))
    require(host.matches(Regex("""http://127\.0\.0\.1:[0-9]{1,5}""")))
    val token = requireNotNull(System.getenv("NOLA_REAL_E2E_TOKEN"))
    val client = liveHttpClient()
    try {
        val api = WebHostApiService(client, SseClient(client), WebHostHttpClientFactory(client))
        val health = NolaJson.Default.parseToJsonElement(java.net.URL("$host/api/health").readText()).jsonObject
        val hostId = health.getValue("host").jsonObject.getValue("id").jsonPrimitive.content
        val owner = api.v2CreateConversation(host, token, "Android queue", permission = AndroidAgentPermissionMode.Cautious)
        assertEquals(AndroidAgentPermissionMode.Cautious, api.conversationPermissionMode(host, token, owner, ""))
        val config = WebAgentProvider.Config(host, token, expectedHostId = hostId, clientId = "android-e2e")
        val peer = WebHostApiService(client, SseClient(client), WebHostHttpClientFactory(client))
        assertFalse(api.handoffStatus(config, owner).active)
        val directory = api.computerConversations(config)
        assertFalse(directory.conversations.single { it.id == owner }.locked)
        val epoch = requireNotNull(directory.storeEpoch)
        val stale = HandoffLease(config, owner, System::nanoTime, UUID.randomUUID().toString())
        try {
            api.changeHandoff(stale, "acquire")
            error("The Host accepted an obsolete chat library")
        } catch (expected: WebHostStatusException) {
            assertEquals(409, expected.statusCode)
            assertEquals("source_store_epoch_mismatch", expected.errorCode)
        }
        assertFalse(peer.handoffStatus(config, owner).active)
        val lease = HandoffLease(config, owner, System::nanoTime, epoch)
        assertTrue(api.changeHandoff(lease, "acquire").owned)
        try {
            assertTrue(api.handoffStatus(config, owner).owned)
            assertTrue(peer.computerConversations(config).conversations.single { it.id == owner }.locked)
            assertFalse(peer.handoffStatus(config, owner).owned)
            assertTrue(api.changeHandoff(lease, "renew").owned)
            try {
                peer.mutateQueue(host, token, owner, WebHostApiService.QueueAction.Enqueue, "blocked", "")
                error("A second client changed a locked conversation")
            } catch (expected: WebHostStatusException) {
                assertEquals(409, expected.statusCode)
                assertEquals("conversation_locked", expected.errorCode)
            }
            val heartbeat = launch {
                while (true) {
                    kotlinx.coroutines.delay(20_000)
                    check(api.changeHandoff(lease, "renew").owned)
                }
            }
            try {
                whileHeld(api, owner, config)
            } finally {
                heartbeat.cancel()
                heartbeat.join()
            }
        } finally {
            assertFalse(api.changeHandoff(lease, "release").active)
        }
        assertFalse(peer.handoffStatus(config, owner).active)
        assertFalse(lease.valid())
    } finally {
        client.close()
    }
}

/** Opt-in only, driven by --android-openai-queue. Never run against a user's paired host. */
class RealOpenAiQueueE2ETest {
    @Test
    fun queuedReplyStreamsOnceAndPersists() = runBlocking {
        val model = System.getenv("NOLA_REAL_E2E_OPENAI_QUEUE")
        assumeTrue(model == "gpt-4.1-mini")
        check(System.getenv("OPENAI_API_KEY") == null && System.getenv("NOLA_E2E_OPENAI_KEY") == null)
        verifyRealHandoff { api, owner, config -> verifyReply(api, owner, config, requireNotNull(model)) }
    }

    private suspend fun verifyReply(api: WebHostApiService, owner: String, config: WebAgentProvider.Config, model: String) {
        val host = config.hostBaseUrl
        val token = config.token
        val hostId = config.expectedHostId
        val marker = "NOLA-" + UUID.randomUUID().toString().take(8)
        val prompt = "只回复这一串字符，不调用工具。$marker"
        val item = requireNotNull(api.mutateQueue(host, token, owner, WebHostApiService.QueueAction.Enqueue, prompt, "").item)
        val turn = api.prepareQueuedTurn(host, token, hostId, owner, item.id, prompt, agentMode = false, handoff = true)
        suspend fun history() = requireNotNull(api.v2ChatHistory(host, token, owner, owner, hostId, "", false))
        assertTrue(history().messages.none { it.role == ChatRole.user })
        assertEquals(item.id, api.getConversationRuntimeSnapshot(host, token, owner).queuedMessages.single().id)
        val streamed = StringBuilder()
        var completed = false
        kotlinx.coroutines.withTimeout(90_000) {
            api.streamBoundAgentRequest(host, token, turn).collect { event ->
                when (event) {
                    is SseEvent.V2TextDelta -> streamed.append(event.delta)
                    SseEvent.V2StreamReset -> streamed.clear()
                    is SseEvent.V2TurnCompleted -> {
                        check(!completed && !event.cancelled && event.status == "completed")
                        completed = true
                    }
                    is SseEvent.V2PermissionRequested, is SseEvent.V2Tool, is SseEvent.DeviceToolRequest,
                    is SseEvent.V2UserQuestion -> error("Unexpected interaction in a text-only turn")
                    is SseEvent.Error -> error("OpenAI queue turn failed")
                    else -> Unit
                }
            }
        }
        check(completed && streamed.contains(marker))
        val receipt = api.remoteSubmission(host, token, turn.reconciliationRequest())
        assertEquals(RemoteSubmissionPhase.Admitted, decodeRemoteSubmissionReceipt(
            receipt.getValue("result").jsonObject, turn.identity, turn.requestDigest,
        ).phase)
        assertTrue(api.getConversationRuntimeSnapshot(host, token, owner).queuedMessages.isEmpty())
        val messages = history().messages
        assertEquals(prompt, messages.single { it.role == ChatRole.user }.text)
        val reply = messages.single { it.role == ChatRole.assistant }
        check(reply.text.contains(marker))
        assertEquals(model, reply.replyAttribution?.modelId)
        val page = api.transcriptPage(config, owner, 0, null, "zh-Hans")
        assertTrue(page.text.contains(prompt) && page.text.contains(reply.text.trim()))
        assertNull(page.next)
    }
}

/**
 * Zero-mock real-scenario Android E2E test against a LIVE `nola web` Host + REAL complex binary
 * files (12-sheet Chinese/English XLSX, 6-slide PPTX, oversized ZIP-bomb XLSX, real strict
 * vision/tool-calling SSE server).
 *
 * Driven by `scripts/run_mobile_real_scenario_e2e.py --platform android` which injects:
 * - `NOLA_REAL_E2E_HOST_URL`
 * - `NOLA_REAL_E2E_FIXTURE_DIR`
 * - `NOLA_REAL_E2E_WORKSPACE_DIR`
 */
class RealHostComplexScenarioE2ETest {

    @Test
    fun liveHostHandoffScopeAndRelease() = runBlocking {
        assumeTrue(!System.getenv("NOLA_REAL_E2E_HOST_URL").isNullOrBlank())
        verifyRealHandoff { api, owner, config ->
            api.v2CreateConversation(config.hostBaseUrl, config.token, "Older chats", permission = AndroidAgentPermissionMode.Cautious)
            val first = api.computerConversations(config, limit = 1)
            val second = api.computerConversations(config, offset = requireNotNull(first.nextOffset), limit = 1)
            assertEquals(first.storeEpoch, second.storeEpoch)
            assertTrue(first.conversations.single().id != second.conversations.single().id)
            val page = api.transcriptPage(config, owner, 0, null, "zh-Hans")
            check(page.text.contains(owner) && page.next == null)
            val control = api.executeSlashCommand(config.hostBaseUrl, config.token, owner, "/permissions cautious", "zh-Hans", "")
            assertTrue(control.ok)
            assertEquals(AndroidAgentPermissionMode.Cautious, api.conversationPermissionMode(config.hostBaseUrl, config.token, owner, ""))
            val queue = api.mutateQueue(config.hostBaseUrl, config.token, owner,
                WebHostApiService.QueueAction.Enqueue, "handoff", "")
            val item = requireNotNull(queue.item)
            val snapshot = api.getConversationRuntimeSnapshot(config.hostBaseUrl, config.token, owner)
            assertEquals(item.id, snapshot.queuedMessages.single().id)
            assertTrue(snapshot.handoff?.owned == true)
            val bound = api.prepareQueuedTurn(config.hostBaseUrl, config.token, config.expectedHostId,
                owner, item.id, item.content, agentMode = false, handoff = true)
            assertFalse("execution_backend" in bound.wireRequest())
            val cancelled = api.remoteSubmission(config.hostBaseUrl, config.token, bound.reconciliationRequest(cancel = true))
            assertEquals(RemoteSubmissionPhase.Cancelled, decodeRemoteSubmissionReceipt(
                cancelled.getValue("result").jsonObject, bound.identity, bound.requestDigest,
            ).phase)
            api.mutateQueue(config.hostBaseUrl, config.token, owner, WebHostApiService.QueueAction.Remove, item.id, "")
        }
    }

    @Test
    fun liveHostTaskListAndResume() = runBlocking {
        val host = System.getenv("NOLA_REAL_E2E_HOST_URL").orEmpty()
        val token = System.getenv("NOLA_REAL_E2E_TOKEN").orEmpty()
        val fixtureRoot = System.getenv("NOLA_REAL_E2E_FIXTURE_DIR").orEmpty()
        assumeTrue(host.isNotBlank() && token.isNotBlank() && fixtureRoot.isNotBlank())
        val owner = File(fixtureRoot, "task-owner.txt").readText()
        val client = liveHttpClient()
        try {
            val api = WebHostApiService(client, SseClient(client), WebHostHttpClientFactory(client))
            val hostId = File(fixtureRoot, "task-host.txt").readText()
            val epoch = File(fixtureRoot, "task-epoch.txt").readText()
            val provider = com.nola.llm.provider.WebAgentProvider(api)
            val configuration = com.nola.llm.provider.WebAgentProvider.Config(host, token, expectedHostId = hostId)
            val progress = provider.conversationProgress(owner, configuration, epoch)
            assertEquals(owner, progress.conversationId)
            assertEquals(96, progress.todos.size)
            var cursor = 0L
            suspend fun next(storeEpoch: String) = api.streamAgentTaskEvents(
                host, token, owner, cursor, expectedHostId = hostId, expectedSourceStoreEpoch = storeEpoch,
            ).filterIsInstance<SseEvent.TaskProjection>().first()
            val stale = runCatching { next("other-store") }.exceptionOrNull()
            assertEquals(409, (stale as? SseStatusException)?.statusCode)
            repeat(2) {
                val received = next(epoch)
                val rows = requireNotNull(received.planRows)
                assertEquals(owner, received.conversationId)
                assertTrue(received.cursor >= cursor)
                assertEquals(96, rows.size)
                assertEquals(progress.todos.map { it.id }, rows.map { it.id })
                assertEquals(progress.todos.map { it.text }, rows.map { it.text })
                assertEquals(progress.todos.map { it.status }, rows.map { it.status })
                assertEquals("任务 0 " + "复核图像和工具回执🌍".repeat(24), rows.first().text)
                assertEquals("mobile-95", rows.last().id)
                assertEquals("in_progress", rows.last().status)
                cursor = received.cursor
            }
        } finally {
            client.close()
        }
    }

    @Test
    fun liveMobileChecksStayScopedToTheSelectedConversation() = runBlocking {
        val host = System.getenv("NOLA_REAL_E2E_HOST_URL").orEmpty()
        val token = System.getenv("NOLA_REAL_E2E_TOKEN").orEmpty()
        assumeTrue(host.isNotEmpty() && token.isNotEmpty())
        val client = liveHttpClient()
        try {
            val api = WebHostApiService(client, SseClient(client), WebHostHttpClientFactory(client))
            val scoped = "mobile +协作?region=a#1"
            val projection = api.streamAgentTaskEvents(host, token, scoped, 0L)
                .filterIsInstance<SseEvent.TaskProjection>().first()
            assertEquals(scoped, projection.conversationId)
            val status = api.verifyNodes(host, token, "")
            assertEquals(status.host.totalNodes, status.nodes.size)
            if (host.startsWith("http://127.0.0.1:")) {
                val existing = api.workerAccess(host, token, "")
                val device = com.nola.data.remote.dto.WorkerTarget(os = "linux", modelSource = "worker", capability = "headless")
                    .resolved(existing, null)
                val issued = api.issueWorkerCode(host, token, "", device)
                val record = api.workerAccess(host, token, "").single { it.id == issued.id }
                assertTrue(record.name == device.name && record.os == device.os && record.source == device.modelSource)
                assertTrue(!record.bound)
                api.revokeWorker(host, token, "", record)
                assertEquals(existing.map { it.id }.toSet(), api.workerAccess(host, token, "").map { it.id }.toSet())
            }
            val one = api.verifyRuns(host, token, "", "mobile-scope-a").single()
            val two = api.verifyRuns(host, token, "", "mobile-scope-b").single()
            assertEquals("mobile-scope-a", one.run.conversationId)
            assertEquals("mobile-scope-b", two.run.conversationId)
            assertTrue(one.run.id != two.run.id)
            assertTrue(api.verifyRuns(host, token, "", "no checks & conversation_id=mobile-scope-b").isEmpty())
            val bots = api.v2ListBots(host, token)["bots"]!!.jsonArray
            val mobile = bots.single { it.jsonObject["name"]?.jsonPrimitive?.content == "Mobile Partner" }
            val botId = mobile.jsonObject.getValue("id").jsonPrimitive.content
            val hostIdentity = requireNotNull(api.getAgentSettings(host, token, modelsOnly = true).hostIdentity)
            assertTrue(hostIdentity.id.isNotBlank())
            assertEquals(com.nola.data.remote.dto.HOST_PERMISSION_PROTOCOL_VERSION, hostIdentity.permissionProtocolVersion)
            val id = UUID.randomUUID()
            val created = api.v2CreateBotConversation(host, token, botId, conversationId = id)
            assertEquals(id.toString(), created.conversationId)
            assertEquals(botId, created.bot.id)
            assertEquals("cautious", created.bot.permissionProfile)
            assertTrue(runCatching { api.v2CreateBotConversation(host, token, botId, conversationId = id) }.isFailure)
            assertFalse(bots.any { it.jsonObject["name"]?.jsonPrimitive?.content == "Desktop Only" })
        } finally {
            client.close()
        }
    }

    @Test
    fun mobileRechecksCurrentProjectAndReceivesWorkerResult() = runBlocking {
        val host = System.getenv("NOLA_REAL_E2E_HOST_URL").orEmpty()
        val token = System.getenv("NOLA_REAL_E2E_TOKEN").orEmpty()
        val fixtureDir = System.getenv("NOLA_REAL_E2E_FIXTURE_DIR").orEmpty()
        val workspace = System.getenv("NOLA_REAL_E2E_WORKSPACE_DIR").orEmpty()
        assumeTrue(host.startsWith("http://127.0.0.1:") && token.isNotEmpty() && fixtureDir.isNotBlank())
        val owner = File(fixtureDir, "worker-owner.txt").readText()
        val client = liveHttpClient()
        try {
            val api = WebHostApiService(client, SseClient(client), WebHostHttpClientFactory(client))
            val nodes = api.verifyNodes(host, token, "")
            val group = VerifyDestination.options(nodes, false).single()
            assertTrue(VerifyDestination.options(nodes, true).isEmpty())
            val project = api.conversationProject(host, token, "", owner)
            val root = requireNotNull(project.folder)
            assertTrue(root.endsWith("/workspace/checks"))
            val baseline = api.verifyRuns(host, token, "", owner)
            val task = WorkerTask(project, group, false, "cat sample.txt", emptyList())
            api.updateConversationWorkspace(host, token, owner, workspace)
            val error = runCatching { api.dispatchWorkerTask(host, token, "", owner, task) }.exceptionOrNull()
            assertEquals("projectChanged", (error as? WorkerTaskIssue)?.key)
            assertEquals(baseline, api.verifyRuns(host, token, "", owner))
            api.updateConversationWorkspace(host, token, owner, root)
            val receipt = api.dispatchWorkerTask(host, token, "", owner, task)
            assertEquals(root, receipt.run.repoRoot)
            val result = kotlinx.coroutines.withTimeout(30_000) {
                var latest = receipt
                while (latest.run.phase == "VERIFYING") {
                    kotlinx.coroutines.delay(350)
                    latest = api.verifyRuns(host, token, "", owner).single { it.run.id == receipt.run.id }
                }
                latest
            }
            assertEquals("AWAITING_APPROVAL", result.run.phase)
            assertEquals("mobile-worker", result.jobs.single().claimedByNodeId)
            assertTrue(result.jobs.single().summary?.contains("Nola mobile checks") == true)
            assertFalse(api.verifyRuns(host, token, "", "mobile-scope-b").any { it.run.id == result.run.id })
            api.verifyDecision(host, token, "", owner, result.run, VerifyDecision.REQUEST_CHANGES)
            val returned = api.verifyRuns(host, token, "", owner).single { it.run.id == result.run.id }
            assertEquals(result.run.epoch + 1, returned.run.epoch)
            assertTrue(returned.jobs.none { it.epoch == returned.run.epoch })
        } finally {
            client.close()
        }
    }

    @Test
    fun realComplexBinaryFilesAndLiveHostMultiTurnApprovalControlStateAndCancel() = runBlocking {
        val hostUrl = System.getenv("NOLA_REAL_E2E_HOST_URL")?.trim().orEmpty()
        val mobileToken = System.getenv("NOLA_REAL_E2E_TOKEN")?.trim().orEmpty()
        val fixtureDirPath = System.getenv("NOLA_REAL_E2E_FIXTURE_DIR")?.trim().orEmpty()
        val workspaceDirPath = System.getenv("NOLA_REAL_E2E_WORKSPACE_DIR")?.trim().orEmpty()
        assumeTrue(
            "Skipping live-Host E2E when NOLA_REAL_E2E_HOST_URL is unset (run scripts/run_mobile_real_scenario_e2e.py)",
            hostUrl.isNotEmpty() && fixtureDirPath.isNotEmpty() && mobileToken.isNotEmpty()
        )

        val fixtureDir = File(fixtureDirPath)
        val xlsxFile = File(fixtureDir, "quarterly_report.xlsx")
        val pptxFile = File(fixtureDir, "architecture_deck.pptx")
        val oversizedXlsx = File(fixtureDir, "zip_bomb_oversized.xlsx")
        assertTrue("Expected real 12-sheet xlsx fixture", xlsxFile.isFile)
        assertTrue("Expected real 6-slide pptx fixture", pptxFile.isFile)
        assertTrue("Expected real oversized xlsx fixture", oversizedXlsx.isFile)

        // 2. Real HTTP + SSE against live `nola web` Host (zero mocks!)
        val client = liveHttpClient()
        try {
            val sseClient = SseClient(client)
            val factory = WebHostHttpClientFactory(client)
            val api = WebHostApiService(client, sseClient, factory)

            suspend fun parse(file: java.io.File) = api.parseDocumentAttachment(
                hostUrl, mobileToken, file.name, "application/octet-stream",
                java.util.Base64.getEncoder().encodeToString(file.readBytes()), "",
            )
            // 1. Real complex binary file parsing (12-sheet XLSX + 6-slide PPTX + OOM zip-bomb cap)
            val xlsxExtracted = requireNotNull(parse(xlsxFile))
            assertTrue("XLSX must decode sharedStrings Chinese text", xlsxExtracted.contains("季度财务汇总"))
            assertTrue("XLSX must decode sentinel marker", xlsxExtracted.contains("Nola-XLSX-Sentinel-2026"))
            assertTrue("XLSX must decode later sheets (Sheet-12)", xlsxExtracted.contains("Sheet-12-Marker"))

            val pptxExtracted = requireNotNull(parse(pptxFile))
            assertTrue("PPTX must decode Chinese slide 1", pptxExtracted.contains("第1页：Nola-PPTX-Sentinel-1"))
            assertTrue("PPTX must decode Chinese slide 6", pptxExtracted.contains("第6页：Nola-PPTX-Sentinel-6"))

            assertTrue("Oversized XLSX must be rejected", parse(oversizedXlsx) == null)

            // Create a real remote conversation on the live Host (with real mobile Bearer + AES-GCM!)
            val remoteConvId = api.v2CreateConversation(hostUrl, token = mobileToken, title = "Android Real E2E",
                permission = AndroidAgentPermissionMode.Cautious)
            assertTrue("Host must issue a remote conversation id", remoteConvId.isNotEmpty())
            assertEquals(AndroidAgentPermissionMode.Cautious, api.conversationPermissionMode(hostUrl, mobileToken, remoteConvId, ""))
            val health = kotlinx.serialization.json.Json.parseToJsonElement(
                java.net.URL("$hostUrl/api/health").readText()
            ).jsonObject
            val hostId = health.getValue("host").jsonObject.getValue("id").jsonPrimitive.content
            val pins = com.nola.llm.provider.HostConversationPins(api, com.nola.llm.provider.WebAgentProvider.Config(
                hostUrl, mobileToken, expectedHostId = hostId, clientId = "android-e2e"
            ))
            val initial = pins.read(listOf(remoteConvId)).getValue(remoteConvId)
            assertTrue(!initial.shelf.pinned && !initial.shelf.archived)
            pins.set(remoteConvId, initial.revision, ConversationShelf.Change.pinned(true))
            val pinned = pins.read(listOf(remoteConvId)).getValue(remoteConvId)
            assertTrue(pinned.shelf.pinned)
            // Pinned and archived exclude each other in Core.
            pins.set(remoteConvId, pinned.revision, ConversationShelf.Change.archived(true))
            val filed = pins.read(listOf(remoteConvId)).getValue(remoteConvId)
            assertTrue(filed.shelf.archived && !filed.shelf.pinned)
            pins.set(remoteConvId, filed.revision, ConversationShelf.Change.archived(false))
            val back = pins.read(listOf(remoteConvId)).getValue(remoteConvId)
            assertTrue(!back.shelf.archived && back.shelf.idleSinceMs > 0)

            // Patch control state using the Host-issued `remoteConvId` (NOT a random local UUID!)
            val patchedControl = api.patchConversationRuntimeState(
                hostBaseUrl = hostUrl,
                token = mobileToken,
                conversationId = remoteConvId,
                patch = ConversationControlPatch(
                    permissionProfile = "cautious",
                    planMode = false,
                    reasoningEffort = "medium",
                )
            )
            assertEquals("cautious", patchedControl.control.permissionProfile)

            // Verify runtime-snapshot persisted control state across reload
            val snap1 = api.getConversationRuntimeSnapshot(hostUrl, token = mobileToken, conversationId = remoteConvId)
            assertEquals("cautious", snap1.control.permissionProfile)
            assertEquals("medium", snap1.control.reasoningEffort)

            val rejected = api.executeSlashCommand(hostUrl, mobileToken, remoteConvId, "/stop other", "ko", "")
            assertTrue(!rejected.ok && rejected.kind == "error" && rejected.output.contains("사용법"))
            val checked = api.executeSlashCommand(hostUrl, mobileToken, remoteConvId, "/thinking", "ko", "")
            assertTrue(checked.ok && checked.output.contains("medium"))
            val instruction = "保留段落\n    和缩进"
            val guide = api.executeSlashCommand(hostUrl, mobileToken, remoteConvId, "/guide " + instruction, "zh-Hans", "")
            assertEquals(instruction, guide.prompt)
            val priority = api.mutateQueue(hostUrl, mobileToken, remoteConvId,
                WebHostApiService.QueueAction.EnqueueNow, instruction, "", expectedRunId = "")
            assertEquals("steer", priority.queuedMessages.single().mode)
            assertTrue(api.mutateQueue(hostUrl, mobileToken, remoteConvId,
                WebHostApiService.QueueAction.Remove, requireNotNull(priority.item).id, "").removed)

            val queued = api.mutateQueue(hostUrl, mobileToken, remoteConvId, WebHostApiService.QueueAction.Enqueue, "保留队列内容", "")
            val item = requireNotNull(queued.item)
            val reloaded = api.getConversationRuntimeSnapshot(hostUrl, mobileToken, remoteConvId)
            assertEquals(item.id, reloaded.queuedMessages.single().id)
            suspend fun requireStaleTarget(action: WebHostApiService.QueueAction, value: String, run: String) {
                try {
                    api.mutateQueue(hostUrl, mobileToken, remoteConvId, action, value, "", expectedRunId = run)
                    error("Another turn was allowed to interrupt the current one")
                } catch (stale: WebHostStatusException) {
                    assertEquals(409, stale.statusCode)
                    assertEquals("queued_message_stale", stale.errorCode)
                }
            }
            requireStaleTarget(WebHostApiService.QueueAction.Steer, item.id, UUID.randomUUID().toString())
            assertEquals("queue", api.getConversationRuntimeSnapshot(hostUrl, mobileToken, remoteConvId).queuedMessages.single().mode)
            val steered = api.mutateQueue(hostUrl, mobileToken, remoteConvId,
                WebHostApiService.QueueAction.Steer, item.id, "", expectedRunId = "")
            assertEquals("steer", steered.queuedMessages.single().mode)
            // Replacing the head on another client after prepare must reject even
            // an identical prompt. The replacement must still be in the queue.
            val frozen = api.prepareQueuedTurn(hostUrl, mobileToken, hostId, remoteConvId, item.id,
                item.content, agentMode = true)
            assertEquals(JsonPrimitive(item.id), frozen.wireRequest()["queued_message_id"])
            assertEquals(JsonPrimitive(item.content), frozen.wireRequest()["content"])
            val removed = api.mutateQueue(hostUrl, mobileToken, remoteConvId, WebHostApiService.QueueAction.Remove, item.id, "")
            assertTrue(removed.removed)
            assertTrue(removed.queuedMessages.isEmpty())
            val replacement = requireNotNull(api.mutateQueue(hostUrl, mobileToken, remoteConvId,
                WebHostApiService.QueueAction.Enqueue, item.content, "").item)
            assertTrue(replacement.id != item.id)
            try {
                api.streamBoundAgentRequest(hostUrl, mobileToken, frozen).toList()
                error("A deleted queue item was admitted")
            } catch (conflict: SseStatusException) {
                assertEquals(409, conflict.statusCode)
            }
            val cancelled = api.remoteSubmission(hostUrl, mobileToken, frozen.reconciliationRequest(cancel = true))
            assertEquals(RemoteSubmissionPhase.Cancelled, decodeRemoteSubmissionReceipt(
                cancelled.getValue("result").jsonObject, frozen.identity, frozen.requestDigest,
            ).phase)
            val afterConflict = api.getConversationRuntimeSnapshot(hostUrl, mobileToken, remoteConvId)
            assertEquals(replacement.id, afterConflict.queuedMessages.single().id)
            val retained = requireNotNull(api.v2ChatHistory(hostUrl, mobileToken, remoteConvId, remoteConvId, hostId, "", false))
            assertTrue(retained.messages.none { it.role == ChatRole.user && it.text == item.content })
            assertTrue(api.mutateQueue(hostUrl, mobileToken, remoteConvId,
                WebHostApiService.QueueAction.Remove, replacement.id, "").removed)

            // Turn 1: Real extracted XLSX content + real AES-GCM encrypted SSE streaming via production `v2StreamMessage`
            val turn1Events = api.v2StreamMessage(
                hostBaseUrl = hostUrl,
                token = mobileToken,
                conversationId = remoteConvId,
                content = "分析季度报告：$xlsxExtracted",
            ).toList()

            val turn1Errors = turn1Events.filterIsInstance<SseEvent.Error>()
            assertTrue("Turn 1 must have zero SSE errors, got: $turn1Errors", turn1Errors.isEmpty())
            val turn1Completed = turn1Events.filterIsInstance<SseEvent.V2TurnCompleted>()
            assertTrue("Turn 1 must receive real V2TurnCompleted SSE event", turn1Completed.isNotEmpty())
            val turn1Text = turn1Events.filterIsInstance<SseEvent.V2TextDelta>().joinToString("") { it.delta }
            assertTrue("Turn 1 must stream real assistant content, got: $turn1Text", turn1Text.contains("ECHO_OK:"))

            // Turn 2: Real tool call overwriting existing workspace file under `cautious` -> triggers real
            // `permission_requested`, approve via `v2RespondPermission`, verify tool executes & file updated!
            val sawPermissionRequest = AtomicBoolean(false)
            val sawToolFinished = AtomicBoolean(false)
            val turn2Text = StringBuilder()
            val turn2Errors = mutableListOf<String>()
            val approvalJob = launch {
                api.v2StreamMessage(
                    hostBaseUrl = hostUrl,
                    token = mobileToken,
                    conversationId = remoteConvId,
                    // Ordinary sends must inherit the conversation policy saved on the real Host.
                    content = "[E2E_TOOL_APPROVAL] 请覆盖 e2e_target.txt",
                ).collect { ev ->
                    when (ev) {
                        is SseEvent.V2PermissionRequested -> {
                            requireStaleTarget(WebHostApiService.QueueAction.EnqueueNow, instruction, "")
                            sawPermissionRequest.set(true)
                            api.v2RespondPermission(
                                hostBaseUrl = hostUrl,
                                token = mobileToken,
                                conversationId = remoteConvId,
                                requestId = ev.requestId,
                                allow = true,
                                scope = "once"
                            )
                        }
                        is SseEvent.PermissionRequest -> {
                            requireStaleTarget(WebHostApiService.QueueAction.EnqueueNow, instruction, "")
                            sawPermissionRequest.set(true)
                            api.v2RespondPermission(
                                hostBaseUrl = hostUrl,
                                token = mobileToken,
                                conversationId = remoteConvId,
                                requestId = ev.id,
                                allow = true,
                                scope = "once"
                            )
                        }
                        is SseEvent.V2ToolStarted -> {
                            val command = requireNotNull(ev.arguments).jsonObject.getValue("command").jsonPrimitive.content
                            assertEquals("printf …", command.commandPreview(ev.name))
                        }
                        is SseEvent.V2ToolFinished -> {
                            assertEquals("bash", ev.name)
                            assertFalse(ev.isError)
                            val label = BuiltinToolNames.summary(ev.name, ev.summary, Locale.SIMPLIFIED_CHINESE)
                            assertTrue(label, label.matches(Regex("""退出码 0 · [0-9]+ 毫秒""")))
                            assertEquals(ev.summary, BuiltinToolNames.summary("BASH", ev.summary, Locale.SIMPLIFIED_CHINESE))
                            sawToolFinished.set(true)
                        }
                        is SseEvent.V2TextDelta -> turn2Text.append(ev.delta)
                        is SseEvent.Error -> turn2Errors.add(ev.message)
                        else -> Unit
                    }
                }
            }
            approvalJob.join()
            assertTrue("Turn 2 must have zero SSE errors, got: $turn2Errors", turn2Errors.isEmpty())
            assertTrue("Turn 2 under cautious mode must trigger real permission_requested", sawPermissionRequest.get())
            assertTrue("Turn 2 must complete approved tool execution", sawToolFinished.get())
            assertTrue(
                "Turn 2 must return post-tool final answer, got: $turn2Text",
                turn2Text.toString().contains("TOOL_APPROVAL_FLOW_VERIFIED")
            )
            if (workspaceDirPath.isNotEmpty()) {
                val targetFile = File(workspaceDirPath, "e2e_target.txt")
                assertEquals("APPROVED_BY_MOBILE_E2E", targetFile.readText().trim())
            }

            // Resolve an actual interactive Core call over the encrypted mobile route.
            if (System.getenv("NOLA_LIVE_MODEL_URL").isNullOrBlank()) {
                val replies = StringBuilder()
                var answered = false
                kotlinx.coroutines.withTimeout(45_000) {
                    api.v2StreamMessage(hostUrl, mobileToken, remoteConvId, "[E2E_ANDROID_QUESTION]").collect { event ->
                        when (event) {
                            is SseEvent.V2UserQuestion -> {
                                assertEquals("Select a report", event.question)
                                api.v2RespondUserInput(hostUrl, mobileToken, remoteConvId, event.requestId, event.options.first())
                            }
                            is SseEvent.V2ToolFinished -> {
                                assertEquals("request_user_input", event.name)
                                assertFalse(event.isError)
                                assertEquals("已收到你的回答", BuiltinToolNames.summary(event.name, event.summary, Locale.SIMPLIFIED_CHINESE))
                                answered = true
                            }
                            is SseEvent.V2TextDelta -> replies.append(event.delta)
                            is SseEvent.Error -> error(event.message)
                            else -> Unit
                        }
                    }
                }
                assertTrue(answered)
                assertTrue(replies.contains("SOURCE_answered"))
            }

            // Turn 3: Toggle plan_mode on live Host & verify runtime-snapshot reflects it
            api.patchConversationRuntimeState(
                hostBaseUrl = hostUrl,
                token = mobileToken,
                conversationId = remoteConvId,
                patch = ConversationControlPatch(planMode = true)
            )
            val snapPlan = api.getConversationRuntimeSnapshot(hostUrl, token = mobileToken, conversationId = remoteConvId)
            assertEquals(true, snapPlan.control.planMode)

            // Reset plan_mode to false for Turn 4 slow-stream cancel
            api.patchConversationRuntimeState(
                hostBaseUrl = hostUrl,
                token = mobileToken,
                conversationId = remoteConvId,
                patch = ConversationControlPatch(planMode = false)
            )

            // Turn 4: Real mid-stream cancellation preserves partial text and unblocks Host cleanly
            val partialCollected = StringBuilder()
            val cancelSent = AtomicBoolean(false)
            val slowJob = launch {
                api.v2StreamMessage(
                    hostBaseUrl = hostUrl,
                    token = mobileToken,
                    conversationId = remoteConvId,
                    content = "[E2E_SLOW_STREAM] 慢速流式测试",
                ).collect { ev ->
                    if (ev is SseEvent.V2TextDelta) {
                        partialCollected.append(ev.delta)
                        if (partialCollected.contains("SLOW_TEXT_PARTIAL_START") && cancelSent.compareAndSet(false, true)) {
                            launch {
                                api.v2CancelConversation(hostUrl, token = mobileToken, conversationId = remoteConvId)
                            }
                        }
                    }
                }
            }
            slowJob.join()
            assertTrue("Slow stream must receive partial text before cancel", partialCollected.contains("SLOW_TEXT_PARTIAL_START"))
            assertTrue("Cancel request must have been sent to live Host", cancelSent.get())

            // Delete remote conversation cleanly
            api.v2DeleteConversation(hostUrl, token = mobileToken, conversationId = remoteConvId)
        } finally {
            client.close()
        }
    }

    private suspend fun mobileJsonRequest(
        client: HttpClient,
        hostUrl: String,
        token: String,
        path: String,
        method: HttpMethod = HttpMethod.Get,
        body: JsonObject? = null,
    ): Pair<Int, JsonObject> {
        val base = hostUrl.trimEnd('/')
        val cleanPath = path.trimStart('/')
        val fullUrl = "$base/api/mobile/$cleanPath"
        val wireBody = if (body != null) {
            NolaJson.Wire.encodeToString(MobileCrypto.encryptJsonObject(body, token))
        } else {
            ""
        }
        val authHeaders = mobileAuthHeaders(
            token = token,
            method = method.value,
            url = fullUrl,
            body = wireBody,
        )
        val resp = client.request(fullUrl) {
            this.method = method
            header("X-Nola-Client", "android")
            if (body != null) {
                header("X-Nola-Mobile-Crypto", "aes-gcm-v1")
                setBody(TextContent(wireBody, ContentType.Application.Json))
            }
            authHeaders.forEach { (k, v) -> header(k, v) }
        }
        val text = resp.bodyAsText()
        val parsed = runCatching {
            val env = NolaJson.Wire.decodeFromString<EncryptedEnvelope>(text)
            MobileCrypto.decryptJsonObject(env, token)
        }.getOrElse {
            runCatching { NolaJson.Wire.parseToJsonElement(text).jsonObject }
                .getOrElse { buildJsonObject {} }
        }
        return resp.status.value to parsed
    }

    @Test
    fun allPagesMemoryDataSourcesSecurityPolicyModelsCapabilitiesAndActivityEndToEnd() = runBlocking {
        val hostUrl = System.getenv("NOLA_REAL_E2E_HOST_URL")?.trim().orEmpty()
        val mobileToken = System.getenv("NOLA_REAL_E2E_TOKEN")?.trim().orEmpty()
        val workspaceDirPath = System.getenv("NOLA_REAL_E2E_WORKSPACE_DIR")?.trim().orEmpty()
        assumeTrue(
            "Skipping live-Host E2E when NOLA_REAL_E2E_HOST_URL is unset (run scripts/run_mobile_real_scenario_e2e.py)",
            hostUrl.isNotEmpty() && mobileToken.isNotEmpty()
        )

        val client = liveHttpClient()
        try {
            // 1. Information / Memory CRUD on live Host
            val memSentinel = "Android-Real-E2E-Memory-${UUID.randomUUID().toString().take(8)}"
            val (memCreateStatus, memCreated) = mobileJsonRequest(
                client = client,
                hostUrl = hostUrl,
                token = mobileToken,
                path = "memory",
                method = HttpMethod.Post,
                body = buildJsonObject {
                    put("title", "Android E2E Memory")
                    put("content", memSentinel)
                    put("scope", "global")
                    put("kind", "preference")
                }
            )
            assertEquals("POST /api/memory must return 200", 200, memCreateStatus)
            val memId = memCreated["item"]?.jsonObject?.get("id")?.jsonPrimitive?.contentOrNull
                ?: memCreated["record"]?.jsonObject?.get("id")?.jsonPrimitive?.contentOrNull
                ?: ""
            assertTrue("Created memory must have non-empty id: $memCreated", memId.isNotEmpty())

            val (memListStatus, memListed) = mobileJsonRequest(client, hostUrl, mobileToken, "memory")
            assertEquals("GET /api/memory must return 200", 200, memListStatus)
            val memItems = memListed["items"]?.jsonArray.orEmpty()
            assertTrue(
                "GET /api/memory must include newly created memory",
                memItems.any { it.jsonObject["content"]?.jsonPrimitive?.contentOrNull?.contains(memSentinel) == true }
            )

            val (memDelStatus, _) = mobileJsonRequest(client, hostUrl, mobileToken, "memory/$memId", HttpMethod.Delete)
            assertTrue("DELETE /api/memory/{id} must succeed, got $memDelStatus", memDelStatus in 200..299)

            // 2. Data Sources CRUD on live Host
            val dsId = "android-e2e-ds-${UUID.randomUUID().toString().take(8)}"
            val dsRoot = workspaceDirPath.ifEmpty { System.getProperty("java.io.tmpdir") }
            val (dsCreateStatus, dsCreated) = mobileJsonRequest(
                client = client,
                hostUrl = hostUrl,
                token = mobileToken,
                path = "data-sources",
                method = HttpMethod.Post,
                body = buildJsonObject {
                    put("id", dsId)
                    put("name", "Android E2E Workspace Source")
                    put("kind", "local_folder")
                    put("path", dsRoot)
                }
            )
            assertEquals("POST /api/data-sources must return 200: $dsCreated", 200, dsCreateStatus)

            val (dsListStatus, dsListed) = mobileJsonRequest(client, hostUrl, mobileToken, "data-sources")
            assertEquals("GET /api/data-sources must return 200", 200, dsListStatus)
            val dsItems = dsListed["data_sources"]?.jsonArray ?: dsListed["items"]?.jsonArray.orEmpty()
            assertTrue(
                "GET /api/data-sources must contain created source $dsId",
                dsItems.any { it.jsonObject["id"]?.jsonPrimitive?.contentOrNull == dsId }
            )

            // 3. Settings & Permissions & Data: GET / PATCH /api/security/policy roundtrip
            val (secGetStatus, secInitial) = mobileJsonRequest(client, hostUrl, mobileToken, "security/policy")
            assertEquals("GET /api/security/policy must return 200", 200, secGetStatus)
            val toolPolicy = secInitial["tool_policy"]?.jsonObject
            assertNotNull("Security policy must contain tool_policy: $secInitial", toolPolicy)
            assertNotNull(
                "Security policy tool_policy must contain boolean is_scratch_workspace: $toolPolicy",
                toolPolicy?.get("is_scratch_workspace")?.jsonPrimitive?.booleanOrNull
            )
            val dataBoundary = secInitial["data_boundary"]?.jsonObject
            assertNotNull("Security policy must contain data_boundary: $secInitial", dataBoundary)
            assertNotNull(
                "Security policy data_boundary must contain boolean memory_host_allowed: $dataBoundary",
                dataBoundary?.get("memory_host_allowed")?.jsonPrimitive?.booleanOrNull
            )

            val (secPatchStatus, secPatched) = mobileJsonRequest(
                client = client,
                hostUrl = hostUrl,
                token = mobileToken,
                path = "security/policy",
                method = HttpMethod.Patch,
                body = buildJsonObject {
                    put("data_boundary", buildJsonObject {
                        put("pii_redaction_mode", "always")
                    })
                }
            )
            assertEquals("PATCH /api/security/policy must return 200", 200, secPatchStatus)
            assertEquals(
                "always",
                secPatched["data_boundary"]?.jsonObject?.get("pii_redaction_mode")?.jsonPrimitive?.contentOrNull
            )

            // Restore default pii_redaction_mode
            val (secRestoreStatus, _) = mobileJsonRequest(
                client = client,
                hostUrl = hostUrl,
                token = mobileToken,
                path = "security/policy",
                method = HttpMethod.Patch,
                body = buildJsonObject {
                    put("data_boundary", buildJsonObject {
                        put("pii_redaction_mode", "auto")
                    })
                }
            )
            assertEquals(200, secRestoreStatus)

            // 4. Production DTO decoding for execution-backends/usage & live Host capability endpoints
            val (usageStatus, usagePayload) = mobileJsonRequest(
                client,
                hostUrl,
                mobileToken,
                "execution-backends/usage",
            )
            assertEquals(
                "GET /api/mobile/execution-backends/usage must return 200: $usagePayload",
                200,
                usageStatus
            )
            val decodedUsage = NolaJson.Wire.decodeFromJsonElement<ExecutionBackendsUsageResponseDto>(usagePayload)
            assertTrue(
                "execution-backends/usage must decode non-empty backends: $decodedUsage",
                decodedUsage.backends.isNotEmpty()
            )
            assertTrue(
                "Every decoded backend must have a non-blank id: ${decodedUsage.backends}",
                decodedUsage.backends.all { it.id.isNotBlank() }
            )
            assertTrue(
                "execution-backends/usage must include valid usageQuota objects: ${decodedUsage.backends}",
                decodedUsage.backends.any { it.usageQuota != null }
            )

            val (connStatus, connPayload) = mobileJsonRequest(client, hostUrl, mobileToken, "model-connections")
            assertEquals("GET /api/mobile/model-connections must return 200: $connPayload", 200, connStatus)
            assertTrue(
                "Seeded e2e_conn model connection must be present in model-connections payload",
                connPayload.toString().contains("e2e_conn")
            )

            val remainingEndpoints = listOf(
                "skills",
                "agent-rooms",
                "goals",
                "automations",
            )
            for (endpoint in remainingEndpoints) {
                val (status, payload) = mobileJsonRequest(client, hostUrl, mobileToken, endpoint)
                assertEquals("GET /api/$endpoint must return 200 on live Host, got $payload", 200, status)
            }
        } finally {
            client.close()
        }
    }

    @Test
    fun testWebHostReconnectAndMobileAgentSettingsRoundtripOnLiveHost() = runBlocking {
        val hostUrl = System.getenv("NOLA_REAL_E2E_HOST_URL")?.trim().orEmpty()
        val mobileToken = System.getenv("NOLA_REAL_E2E_TOKEN")?.trim().orEmpty()
        assumeTrue(
            "Skipping live-Host E2E when NOLA_REAL_E2E_HOST_URL is unset (run scripts/run_mobile_real_scenario_e2e.py)",
            hostUrl.isNotEmpty() && mobileToken.isNotEmpty()
        )

        // Session 1: connect to live Host, decode real AgentSettingsResponse via production Kotlinx DTO, create conversation.
        val client1 = liveHttpClient()
        val createdConvId: String
        val hostId1: String
        try {
            val health1 = NolaJson.Default.parseToJsonElement(
                java.net.URL("$hostUrl/api/health").readText()
            ).jsonObject
            hostId1 = health1.getValue("host").jsonObject.getValue("id").jsonPrimitive.content
            assertTrue("Host id must be non-empty", hostId1.isNotEmpty())

            val (settingsStatus1, settings1) = mobileJsonRequest(client1, hostUrl, mobileToken, "agent/settings")
            assertEquals("GET /api/mobile/agent/settings must return 200: $settings1", 200, settingsStatus1)
            val decodedSettings1 = NolaJson.Wire.decodeFromJsonElement<AgentSettingsResponse>(settings1)
            assertTrue(
                "AgentSettingsResponse must decode non-empty executionBackends: $decodedSettings1",
                decodedSettings1.executionBackends.isNotEmpty()
            )
            val installCommands1 = decodedSettings1.executionBackends.flatMap { it.installCommands }
            assertTrue(
                "AgentSettingsResponse executionBackends must include decoded installCommands",
                installCommands1.isNotEmpty() && installCommands1.all { it.command.isNotBlank() }
            )
            val seededMcp1 = decodedSettings1.mcpServers.orEmpty().firstOrNull {
                it.serverId == "e2e_stdio_mcp" || it.name == "E2E Stdio Echo"
            }
            assertNotNull(
                "Seeded Stdio MCP server with null endpoint must decode into AgentSettingsResponse.mcpServers: ${decodedSettings1.mcpServers}",
                seededMcp1
            )
            assertNull("Seeded Stdio MCP server must preserve null endpoint", seededMcp1?.endpoint)

            val api1 = WebHostApiService(client1, SseClient(client1), WebHostHttpClientFactory(client1))
            createdConvId = api1.v2CreateConversation(hostUrl, token = mobileToken, title = "Android Reconnect E2E")
            val inherited = api1.getConversationRuntimeSnapshot(hostUrl, mobileToken, createdConvId).control.permissionProfile
            assertEquals(inherited, api1.conversationPermissionMode(hostUrl, mobileToken, createdConvId, "").wireValue)
            assertTrue("Session 1 must create conversation", createdConvId.isNotEmpty())
        } finally {
            client1.close()
        }

        // Session 2: simulate Android disconnect & reconnect with a brand-new HTTP client + WebHostApiService.
        val client2 = liveHttpClient()
        try {
            val health2 = NolaJson.Default.parseToJsonElement(
                java.net.URL("$hostUrl/api/health").readText()
            ).jsonObject
            val hostId2 = health2.getValue("host").jsonObject.getValue("id").jsonPrimitive.content
            assertEquals("Reconnected Host id must match", hostId1, hostId2)

            val (settingsStatus2, settings2) = mobileJsonRequest(client2, hostUrl, mobileToken, "agent/settings")
            assertEquals("Reconnected GET /api/mobile/agent/settings must return 200: $settings2", 200, settingsStatus2)
            val decodedSettings2 = NolaJson.Wire.decodeFromJsonElement<AgentSettingsResponse>(settings2)
            assertTrue(
                "Reconnected AgentSettingsResponse must decode non-empty executionBackends",
                decodedSettings2.executionBackends.isNotEmpty()
            )
            val seededMcp2 = decodedSettings2.mcpServers.orEmpty().firstOrNull {
                it.serverId == "e2e_stdio_mcp" || it.name == "E2E Stdio Echo"
            }
            assertNotNull("Reconnected AgentSettingsResponse must retain seeded Stdio MCP server", seededMcp2)
            assertNull("Reconnected Stdio MCP server must preserve null endpoint", seededMcp2?.endpoint)

            val (snapshotStatus, snapshotBody) = mobileJsonRequest(
                client2,
                hostUrl,
                mobileToken,
                "chat/conversations/$createdConvId/runtime-snapshot",
            )
            assertEquals("Reconnected runtime-snapshot must return 200: $snapshotBody", 200, snapshotStatus)
            val decodedSnapshot = ConversationRuntimeSnapshotDecoder.decode(createdConvId, snapshotBody)
            assertEquals(createdConvId, decodedSnapshot.conversationId)
            assertTrue("Decoded runtime snapshot must have valid schemaVersion", decodedSnapshot.schemaVersion >= 1)
        } finally {
            client2.close()
        }
    }

    @Test
    fun contractLockstepProjectionJournalAndDeviceToolSseRouting() {
        // 1. ConversationProjectionV1Decoder must accept Core tool parts carrying display_category,
        //    is_plumbing, execution_stage and error parts carrying message without throwing.
        val messageId = "msg-lockstep-1"
        val coreToolPart = buildJsonObject {
            put("kind", "tool")
            put("part_id", "part-tool-1")
            put("revision", 3L)
            put("tool_call_id", "call-lockstep-1")
            put("capability_id", "grep_search")
            putJsonObject("execution_source") {
                put("kind", "model")
            }
            put("state", "completed")
            put("display_key", "tool.grep_search")
            put("display_category", "search")
            put("is_plumbing", true)
            put("execution_stage", "discover")
            put("title", "Search workspace")
            put("summary", "Found 2 matches")
            putJsonObject("origin") {
                put("kind", "builtin")
                put("provider_id", "core")
                put("provider_title", "Core")
                put("namespace", "workspace")
            }
            put("permission", JsonNull)
            putJsonObject("input") { put("query", "AgentSettingsResponse") }
            putJsonObject("output") { put("matches", 2) }
            put("output_preview", "2 matches")
            put("full_output", JsonNull)
            putJsonArray("artifacts") {}
            put("started_at_ms", 1700000000000L)
            put("finished_at_ms", 1700000000250L)
            putJsonArray("affected_resources") {}
        }
        val decodedTool = ConversationProjectionV1Decoder.decodeDisplayPart(coreToolPart, messageId)
        assertTrue("Expected decoded Part.Tool, got $decodedTool", decodedTool is ConversationProjectionV1.Part.Tool)
        val toolPart = decodedTool as ConversationProjectionV1.Part.Tool
        assertEquals("call-lockstep-1", toolPart.toolCallId)
        assertEquals("grep_search", toolPart.capabilityId)
        assertEquals(ConversationProjectionV1.ActivityState.Completed, toolPart.state)

        val coreErrorPart = buildJsonObject {
            put("kind", "error")
            put("part_id", "part-err-1")
            put("revision", 4L)
            put("code", "tool_timeout")
            put("display_key", "error.tool_timeout")
            put("recoverable", true)
            put("message", "Tool execution timed out after 30s")
        }
        val decodedError = ConversationProjectionV1Decoder.decodeDisplayPart(coreErrorPart, messageId)
        assertTrue("Expected decoded Part.Error, got $decodedError", decodedError is ConversationProjectionV1.Part.Error)
        val errorPart = decodedError as ConversationProjectionV1.Part.Error
        assertEquals("tool_timeout", errorPart.code)
        assertEquals("Tool execution timed out after 30s", errorPart.message)

        // 2. AndroidJournalPresentation must strip journal-only tool hints (display_category, is_plumbing,
        //    execution_stage) and preserve error.message when presenting journal heads.
        val identity = buildJsonObject {
            put("host_id", "host-lockstep")
            put("conversation_id", "conv-lockstep")
            put("assistant_message_id", messageId)
            put("run_id", "run-lockstep-1")
        }
        val cursor = buildJsonObject {
            put("identity", identity)
            put("sequence", "2")
            put("record_digest", "sha256:lockstep")
        }
        val toolBodies = mapOf(
            "tool_input" to """{"protocol_version":1,"value":{"query":"AgentSettingsResponse"}}""",
            "tool_output" to """{"protocol_version":1,"value":{"matches":2}}""",
            "tool_output_text" to "2 matches",
            "tool_artifacts" to """{"protocol_version":1,"artifacts":[]}""",
        )
        val toolHead = buildJsonObject {
            put("identity", identity)
            put("part_id", "part-tool-1")
            put("generation", "1")
            put("revision", "1")
            put("metadata_revision", "1")
            putJsonObject("order_key") {
                put("section", "transcript")
                put("position", "1")
            }
            putJsonObject("metadata") {
                put("kind", "tool")
                putJsonObject("data") {
                    put("tool_call_id", "call-lockstep-1")
                    put("capability_id", "grep_search")
                    putJsonObject("execution_source") { put("kind", "model") }
                    put("state", "completed")
                    put("display_key", "tool.grep_search")
                    put("display_category", "search")
                    put("is_plumbing", true)
                    put("execution_stage", "discover")
                    putJsonObject("title") {
                        put("kind", "inline")
                        put("value", "Search workspace")
                    }
                    putJsonObject("summary") {
                        put("kind", "inline")
                        put("value", "Found 2 matches")
                    }
                    putJsonObject("origin") {
                        put("kind", "builtin")
                        putJsonObject("provider_id") {
                            put("kind", "inline")
                            put("value", "core")
                        }
                        putJsonObject("provider_title") {
                            put("kind", "inline")
                            put("value", "Core")
                        }
                        putJsonObject("namespace") {
                            put("kind", "inline")
                            put("value", "workspace")
                        }
                    }
                    put("permission", JsonNull)
                    put("full_output", JsonNull)
                    put("started_at_ms", "1700000000000")
                    put("finished_at_ms", "1700000000250")
                    putJsonObject("affected_resources") {
                        put("kind", "inline")
                        putJsonArray("value") {}
                    }
                }
            }
            putJsonArray("bodies") {
                for ((fieldName, content) in toolBodies) {
                    val bytes = content.toByteArray(Charsets.UTF_8).size
                    add(buildJsonObject {
                        put("field", fieldName)
                        put("content_generation", "1")
                        put("content_root", "root-$fieldName")
                        put("utf8_bytes", bytes.toString())
                    })
                }
            }
        }
        val errorHead = buildJsonObject {
            put("identity", identity)
            put("part_id", "part-err-1")
            put("generation", "1")
            put("revision", "2")
            put("metadata_revision", "1")
            putJsonObject("order_key") {
                put("section", "transcript")
                put("position", "2")
            }
            putJsonObject("metadata") {
                put("kind", "error")
                putJsonObject("data") {
                    put("code", "tool_timeout")
                    put("display_key", "error.tool_timeout")
                    put("recoverable", true)
                    put("message", "Journal error detail")
                }
            }
            put("bodies", JsonArray(emptyList()))
        }
        val presentation = AndroidJournalPresentation { cmd ->
            when (cmd["type"]?.jsonPrimitive?.contentOrNull) {
                "open_assistant_journal_snapshot" -> buildJsonObject {
                    put("snapshot_id", "snap-1")
                    put("at", cursor)
                }
                "read_assistant_journal_parts" -> buildJsonObject {
                    put("at", cursor)
                    put("parts", JsonArray(listOf(toolHead, errorHead)))
                    put("next_part_id", JsonNull)
                }
                "read_assistant_journal_range" -> {
                    val fieldName = cmd["content"]?.jsonObject?.get("field")?.jsonPrimitive?.contentOrNull.orEmpty()
                    val text = toolBodies.getValue(fieldName)
                    val total = text.toByteArray(Charsets.UTF_8).size
                    buildJsonObject {
                        put("offset_bytes", "0")
                        put("next_offset_bytes", total.toString())
                        put("total_utf8_bytes", total.toString())
                        put("end_of_content", true)
                        put("text", text)
                    }
                }
                "release_assistant_journal_snapshot" -> buildJsonObject { put("ok", true) }
                else -> error("Unexpected journal command: $cmd")
            }
        }
        val journalParts = presentation.partsFor(cursor, localRevision = 7L)
        assertEquals(2, journalParts.size)
        val presentedTool = journalParts[0] as ConversationProjectionV1.Part.Tool
        assertEquals("call-lockstep-1", presentedTool.toolCallId)
        assertEquals("grep_search", presentedTool.capabilityId)
        val presentedError = journalParts[1] as ConversationProjectionV1.Part.Error
        assertEquals("tool_timeout", presentedError.code)
        assertEquals("Journal error detail", presentedError.message)

        // 3. SseClient must route Core `device_tool_request` SSE frames carrying nested `trace`
        //    to SseEvent.DeviceToolRequest rather than hijacking them as AgentTraceEvent.
        val deviceToolSseFrame = buildJsonObject {
            put("type", "device_tool_request")
            put("id", "dev-req-42")
            put("nonce", "nonce-42")
            put("host_id", "host-lockstep")
            put("client_id", "android-e2e")
            put("session_id", "conv-lockstep")
            put("tool_name", "device_search_contacts")
            put("capability", "contacts")
            putJsonObject("arguments") {
                put("query", "Alice")
                put("limit", 5)
            }
            put("expires_at", 1799999999000L)
            put("protocol_version", 1)
            putJsonObject("trace") {
                put("trace_id", "tr-42")
                put("span_id", "sp-42")
                put("kind", "tool_call")
                put("status", "started")
                putJsonObject("payload") {
                    put("tool", "device_search_contacts")
                }
            }
        }
        val decodedSse = decodeSsePayload(
            payload = NolaJson.Wire.encodeToString(JsonObject.serializer(), deviceToolSseFrame),
            mobileCryptoToken = null,
        )
        assertTrue(
            "device_tool_request with nested trace must route to SseEvent.DeviceToolRequest, got: $decodedSse",
            decodedSse is SseEvent.DeviceToolRequest
        )
        val deviceToolEvent = decodedSse as SseEvent.DeviceToolRequest
        assertEquals("dev-req-42", deviceToolEvent.id)
        assertEquals("device_search_contacts", deviceToolEvent.toolName)
        assertEquals("contacts", deviceToolEvent.capability)
        assertEquals("conv-lockstep", deviceToolEvent.sessionId)
        assertEquals("Alice", deviceToolEvent.arguments["query"]?.jsonPrimitive?.contentOrNull)

        // 4. Real closed TCP port + ServerSocket verification of AndroidHostReadGate:
        //    16 concurrent automatic reads against an offline paired Host must coalesce into 1 physical
        //    TCP attempt and suppress subsequent background polls for 30s, while `retry = true` probes immediately.
        runBlocking {
            val closedPort = java.net.ServerSocket(0, 8, java.net.InetAddress.getByName("127.0.0.1")).use { it.localPort }
            val deadBaseUrl = "http://127.0.0.1:$closedPort"
            val physicalProbes = java.util.concurrent.atomic.AtomicInteger(0)
            val probeClient = HttpClient(CIO) {
                install(HttpTimeout) {
                    connectTimeoutMillis = 1_500
                    requestTimeoutMillis = 1_500
                }
            }
            try {
                val refusedCount = java.util.concurrent.atomic.AtomicInteger(0)
                val jobs = (0 until 16).map {
                    launch(kotlinx.coroutines.Dispatchers.IO) {
                        try {
                            com.nola.data.remote.api.AndroidHostReadGate.read(deadBaseUrl, retry = false) {
                                physicalProbes.incrementAndGet()
                                probeClient.request("$deadBaseUrl/api/health") { method = HttpMethod.Get }
                            }
                        } catch (t: Throwable) {
                            if (com.nola.data.remote.api.AndroidHostReadGate.isOfflineException(t)) {
                                refusedCount.incrementAndGet()
                            }
                        }
                    }
                }
                jobs.forEach { it.join() }
                assertEquals("All 16 automatic callers must receive offline refusal", 16, refusedCount.get())
                assertEquals("Concurrent automatic callers must coalesce into 1 physical TCP attempt", 1, physicalProbes.get())

                // Subsequent automatic background calls within 30s must short-circuit with 0 physical probes
                var shortCircuited = false
                try {
                    com.nola.data.remote.api.AndroidHostReadGate.read(deadBaseUrl, retry = false) {
                        physicalProbes.incrementAndGet()
                        "unexpected"
                    }
                } catch (t: java.net.ConnectException) {
                    shortCircuited = true
                }
                assertTrue("Automatic background call during 30s offline window must short-circuit", shortCircuited)
                assertEquals(1, physicalProbes.get())

                // Manual `retry = true` must immediately execute a fresh probe and transition origin to Ready
                java.net.ServerSocket(closedPort, 8, java.net.InetAddress.getByName("127.0.0.1")).use { liveSocket ->
                    val responder = Thread {
                        runCatching {
                            liveSocket.soTimeout = 3_000
                            liveSocket.accept().use { client ->
                                val out = client.getOutputStream()
                                val body = "{\"ok\":true}"
                                val resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: ${body.length}\r\nConnection: close\r\n\r\n$body"
                                out.write(resp.toByteArray(Charsets.UTF_8))
                                out.flush()
                            }
                        }
                    }.apply { isDaemon = true; start() }

                    val recoveredStatus = com.nola.data.remote.api.AndroidHostReadGate.read(deadBaseUrl, retry = true) {
                        physicalProbes.incrementAndGet()
                        probeClient.request("$deadBaseUrl/api/health") { method = HttpMethod.Get }.status.value
                    }
                    responder.join(2_000)
                    assertEquals(200, recoveredStatus)
                    assertEquals("Manual retry = true must trigger physical probe #2", 2, physicalProbes.get())
                }
            } finally {
                probeClient.close()
            }
        }
    }
}

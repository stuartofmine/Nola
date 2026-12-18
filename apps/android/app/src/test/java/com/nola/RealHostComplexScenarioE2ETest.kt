// SPDX-License-Identifier: Apache-2.0
package com.nola

import com.nola.core.NolaJson
import com.nola.data.local.ConversationControlPatch
import com.nola.data.remote.api.WebHostApiService
import com.nola.data.remote.api.WebHostHttpClientFactory
import com.nola.data.remote.api.mobileAuthHeaders
import com.nola.data.remote.mobile_crypto.EncryptedEnvelope
import com.nola.data.remote.mobile_crypto.MobileCrypto
import com.nola.data.remote.sse.SseClient
import com.nola.data.remote.sse.SseEvent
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
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean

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

    private fun liveHttpClient(): HttpClient = HttpClient(CIO) {
        install(HttpTimeout) {
            requestTimeoutMillis = 60_000
            connectTimeoutMillis = 15_000
            socketTimeoutMillis = 60_000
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
            val remoteConvId = api.v2CreateConversation(hostUrl, token = mobileToken, title = "Android Real E2E")
            assertTrue("Host must issue a remote conversation id", remoteConvId.isNotEmpty())
            val health = kotlinx.serialization.json.Json.parseToJsonElement(
                java.net.URL("$hostUrl/api/health").readText()
            ).jsonObject
            val hostId = health.getValue("host").jsonObject.getValue("id").jsonPrimitive.content
            val pins = com.nola.llm.provider.HostConversationPins(api, com.nola.llm.provider.WebAgentProvider.Config(
                hostUrl, mobileToken, expectedHostId = hostId, clientId = "android-e2e"
            ))
            val initial = pins.read(listOf(remoteConvId)).getValue(remoteConvId)
            assertTrue(!initial.pinned)
            pins.set(remoteConvId, initial.revision, true)
            val pinned = pins.read(listOf(remoteConvId)).getValue(remoteConvId)
            assertTrue(pinned.pinned)
            pins.set(remoteConvId, pinned.revision, false)
            assertTrue(!pins.read(listOf(remoteConvId)).getValue(remoteConvId).pinned)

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
                    content = "[E2E_TOOL_APPROVAL] 请覆盖 e2e_target.txt",
                    permissionProfile = "cautious",
                ).collect { ev ->
                    when (ev) {
                        is SseEvent.V2PermissionRequested -> {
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
                        is SseEvent.V2ToolFinished -> sawToolFinished.set(true)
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
            assertTrue("Security policy must contain data_boundary", secInitial.containsKey("data_boundary"))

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

            // 4. Models, Capabilities & Activity on live Host
            val endpoints = listOf(
                "model-connections",
                "execution-backends/usage",
                "skills",
                "agent-rooms",
                "goals",
                "automations",
            )
            for (endpoint in endpoints) {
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

        // Session 1: connect to live Host, verify health + mobile agent settings + create conversation.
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

            val api1 = WebHostApiService(client1, SseClient(client1), WebHostHttpClientFactory(client1))
            createdConvId = api1.v2CreateConversation(hostUrl, token = mobileToken, title = "Android Reconnect E2E")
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

            val (snapshotStatus, snapshotBody) = mobileJsonRequest(
                client2,
                hostUrl,
                mobileToken,
                "chat/conversations/$createdConvId/runtime-snapshot",
            )
            assertEquals("Reconnected runtime-snapshot must return 200: $snapshotBody", 200, snapshotStatus)
            assertEquals(
                createdConvId,
                snapshotBody["conversation_id"]?.jsonPrimitive?.contentOrNull
            )
        } finally {
            client2.close()
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
package com.nola

import com.nola.core.AndroidAgentPermissionAction
import com.nola.data.remote.api.PinnedCertificateTrustManager
import com.nola.data.remote.api.isLocalOrPrivateWebHost
import com.nola.data.remote.sse.SseEvent
import com.nola.domain.model.ChatMemoryProfile
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.model.ProcessingState
import com.nola.domain.model.decodeAgentThinkingFromMeta
import com.nola.domain.model.decodeHostToolEventsFromMeta
import com.nola.ui.screen.chat.ChatPermissionSession
import com.nola.ui.screen.chat.dismissingDisplayedError
import com.nola.ui.screen.chat.ChatUiState
import com.nola.ui.screen.chat.ChatViewModel
import com.nola.ui.screen.chat.LaunchedAgentPermissionTracker
import com.nola.ui.screen.chat.V2UserQuestionPrompt
import com.nola.ui.screen.chat.cancelV2GenerationWithIdleReset
import com.nola.ui.screen.chat.completeV2TurnState
import com.nola.ui.screen.chat.projectV2ExpertReply
import com.nola.ui.screen.intelligence.IntelligenceEntryKind
import com.nola.ui.screen.intelligence.IntelligenceUiState
import com.nola.ui.screen.intelligence.applyMemoryMutation
import com.nola.ui.screen.intelligence.deleteIntelligenceEntry
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.security.KeyStore
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class AndroidP0BugFixesTest {

    // BUG-01: Concurrent hybrid device tool approvals must stay isolated by request ID.
    @Test
    fun concurrentDeviceToolApprovalsMatchStrictlyById() {
        val session = ChatPermissionSession()
        val requestA = SseEvent.DeviceToolRequest(
            id = "req-a",
            nonce = "nonce-a",
            hostId = "host-1",
            clientId = "client-1",
            sessionId = "conv-1",
            toolName = "calendar_read",
            capability = "calendar",
            arguments = JsonObject(emptyMap()),
            args = mapOf("range" to "today"),
            expiresAt = 4_000_000_000L,
            protocolVersion = 1,
        )
        val requestB = SseEvent.DeviceToolRequest(
            id = "req-b",
            nonce = "nonce-b",
            hostId = "host-1",
            clientId = "client-1",
            sessionId = "conv-1",
            toolName = "files_read",
            capability = "files_read",
            arguments = JsonObject(emptyMap()),
            args = mapOf("path" to "notes.md"),
            expiresAt = 4_000_000_000L,
            protocolVersion = 1,
        )

        session.putDeviceToolRequest(requestA)
        session.putDeviceToolRequest(requestB)

        assertTrue(session.hasDeviceToolRequest("req-a"))
        assertTrue(session.hasDeviceToolRequest("req-b"))
        assertEquals(requestA, session.deviceToolRequest("req-a"))
        assertEquals(requestB, session.deviceToolRequest("req-b"))
        assertNull(session.deviceToolRequest("req-missing"))

        // Approving A must return A (never B) and keep B queued intact.
        val takenA = session.takeDeviceToolRequest("req-a")
        assertEquals("req-a", takenA?.id)
        assertEquals("calendar_read", takenA?.toolName)
        assertFalse(session.hasDeviceToolRequest("req-a"))
        assertTrue(session.hasDeviceToolRequest("req-b"))

        // Approving B afterwards still returns B cleanly.
        val takenB = session.takeDeviceToolRequest("req-b")
        assertEquals("req-b", takenB?.id)
        assertEquals("files_read", takenB?.toolName)
        assertTrue(session.deviceToolRequests().isEmpty())
    }

    // BUG-03: Deleting a modified memory/preference entry must surface error in UI state instead of crashing.
    @Test
    fun deletingModifiedMemoryEntrySurfacesErrorWithoutUncaughtCrash() = runBlocking {
        val initialProfile = ChatMemoryProfile(
            userPreferences = listOf("Prefer concise answers"),
            longTermMemory = listOf("Updated in background"),
        )
        val uiState = MutableStateFlow(
            IntelligenceUiState(
                profile = initialProfile,
                isSaving = true,
                isLoadingProfile = false,
            )
        )
        val saveMutex = Mutex()
        var saveInvoked = false
        var committedInvoked = false

        applyMemoryMutation(
            uiState = uiState,
            saveMutex = saveMutex,
            save = { saveInvoked = true },
            onCommitted = { committedInvoked = true },
        ) { profile ->
            deleteIntelligenceEntry(
                profile = profile,
                kind = IntelligenceEntryKind.Memory,
                index = 0,
                expectedValue = "Stale value before background edit",
            )
        }

        assertFalse(saveInvoked)
        assertFalse(committedInvoked)
        assertFalse(uiState.value.isSaving)
        assertEquals(0L, uiState.value.saveRevision)
        assertNotNull(uiState.value.errorMessage)
        assertTrue(uiState.value.errorMessage!!.contains("changed"))

        // When the expected value matches the latest profile, deletion succeeds cleanly.
        var savedProfile: ChatMemoryProfile? = null
        uiState.value = uiState.value.copy(isSaving = true, errorMessage = null)
        applyMemoryMutation(
            uiState = uiState,
            saveMutex = saveMutex,
            save = { savedProfile = it },
            onCommitted = { committedInvoked = true },
        ) { profile ->
            deleteIntelligenceEntry(
                profile = profile,
                kind = IntelligenceEntryKind.Memory,
                index = 0,
                expectedValue = "Updated in background",
            )
        }

        assertTrue(committedInvoked)
        assertFalse(uiState.value.isSaving)
        assertNull(uiState.value.errorMessage)
        assertEquals(1L, uiState.value.saveRevision)
        assertEquals(emptyList<String>(), savedProfile?.longTermMemory)
        assertEquals(listOf("Prefer concise answers"), savedProfile?.userPreferences)
    }

    // BUG-04: Self-signed LAN HTTPS cert with matching SHA-256 pin is accepted; wrong/expired/empty/untrusted-public rejected.
    @Test
    fun pinnedSelfSignedLanCertAcceptedAndWrongOrExpiredOrPublicRejected() {
        assertTrue(isLocalOrPrivateWebHost("https://192.168.1.42:5001"))
        assertTrue(isLocalOrPrivateWebHost("https://127.0.0.1:5001"))
        assertTrue(isLocalOrPrivateWebHost("https://macbook.local:5001"))
        assertTrue(isLocalOrPrivateWebHost("https://10.0.0.5:5001"))
        assertFalse(isLocalOrPrivateWebHost("https://nola.example.com"))
        assertFalse(isLocalOrPrivateWebHost("https://8.8.8.8:5001"))

        val validCert = generateSelfSignedCertificate(expired = false)
        val validPin = sha256Hex(validCert.encoded)
        val wrongPin = "0".repeat(64)

        // Matching pin on LAN host accepts valid self-signed certificate.
        val lanTrustManager = PinnedCertificateTrustManager(
            expectedSha256 = validPin,
            allowSelfSignedPin = true,
        )
        lanTrustManager.checkServerTrusted(arrayOf(validCert), "RSA")

        // Mismatched pin is strictly rejected.
        val wrongPinTrustManager = PinnedCertificateTrustManager(
            expectedSha256 = wrongPin,
            allowSelfSignedPin = true,
        )
        try {
            wrongPinTrustManager.checkServerTrusted(arrayOf(validCert), "RSA")
            fail("Expected mismatched SHA-256 pin to throw CertificateException")
        } catch (_: CertificateException) {
            // Expected
        }

        // Empty or null chain is strictly rejected.
        try {
            lanTrustManager.checkServerTrusted(emptyArray(), "RSA")
            fail("Expected empty certificate chain to throw CertificateException")
        } catch (_: CertificateException) {
            // Expected
        }
        try {
            lanTrustManager.checkServerTrusted(null, "RSA")
            fail("Expected null certificate chain to throw CertificateException")
        } catch (_: CertificateException) {
            // Expected
        }

        // Expired self-signed cert is rejected even when pin matches.
        val expiredCert = generateSelfSignedCertificate(expired = true)
        val expiredPin = sha256Hex(expiredCert.encoded)
        val expiredLanTrustManager = PinnedCertificateTrustManager(
            expectedSha256 = expiredPin,
            allowSelfSignedPin = true,
        )
        try {
            expiredLanTrustManager.checkServerTrusted(arrayOf(expiredCert), "RSA")
            fail("Expected expired pinned certificate to throw CertificateException")
        } catch (_: CertificateException) {
            // Expected
        }

        // Self-signed cert on public host (allowSelfSignedPin = false) is still rejected by platform CA check.
        val publicTrustManager = PinnedCertificateTrustManager(
            expectedSha256 = validPin,
            allowSelfSignedPin = false,
        )
        try {
            publicTrustManager.checkServerTrusted(arrayOf(validCert), "RSA")
            fail("Expected self-signed certificate on public host to fail CA verification")
        } catch (_: CertificateException) {
            // Expected
        }
    }

    // BUG-06: Activity recreation must not re-launch or lose active permission picker request.
    @Test
    fun launchedAgentPermissionTrackerSurvivesRecreationAndGuardsDuplicateLaunch() {
        val tracker = LaunchedAgentPermissionTracker()
        val docAction = AndroidAgentPermissionAction.OpenDocument(requestId = "perm-1", write = true)

        // First launch succeeds.
        assertTrue(tracker.beginLaunch(docAction))
        // Recomposition / Activity recreation for same requestId must NOT re-launch.
        assertFalse(tracker.beginLaunch(docAction))
        assertEquals(docAction, tracker.current())

        // Wrong launcher type does not accidentally consume the active request.
        assertNull(tracker.consume(AndroidAgentPermissionAction.PickVisualMedia::class.java))
        assertEquals(docAction, tracker.current())

        // Matching launcher callback consumes the request and clears tracker.
        val consumed = tracker.consume(AndroidAgentPermissionAction.OpenDocument::class.java)
        assertEquals(docAction, consumed)
        assertNull(tracker.current())
    }

    // BUG-07 & BUG-08: V2 expert replies are projected and V2 turn completion preserves thinking + tool cards.
    @Test
    fun v2ExpertRepliesProjectAndTurnCompletionPreservesThinkingAndToolMeta() {
        val convId = "conv-v2-1"
        val userMsgId = "user-msg-1"
        val turnId = "turn-1"

        // BUG-07: Multiple expert replies project under the parent user message key.
        var replies = emptyMap<ChatViewModel.ExpertParentMessageKey, List<ChatViewModel.ConversationExpertReply>>()
        replies = projectV2ExpertReply(
            existing = replies,
            conversationId = convId,
            parentUserMessageId = userMsgId,
            turnId = turnId,
            event = SseEvent.V2ExpertReply(
                roomId = "room-1",
                expertId = "architect",
                expertName = "Architect",
                role = "system_design",
                content = "Use a map keyed by request ID.",
            ),
        )
        replies = projectV2ExpertReply(
            existing = replies,
            conversationId = convId,
            parentUserMessageId = userMsgId,
            turnId = turnId,
            event = SseEvent.V2ExpertReply(
                roomId = "room-1",
                expertId = "reviewer",
                expertName = "Reviewer",
                role = "security",
                content = "Also verify certificate validity.",
            ),
        )

        val key = ChatViewModel.ExpertParentMessageKey(convId, userMsgId)
        val projected = replies[key].orEmpty()
        assertEquals(2, projected.size)
        assertEquals("Architect", projected[0].participant.displayName)
        assertEquals("Use a map keyed by request ID.", projected[0].text)
        assertEquals("Reviewer", projected[1].participant.displayName)
        assertEquals("Also verify certificate validity.", projected[1].text)

        // BUG-08: Completing a V2 turn encodes thinking and tool events into assistantMsg.meta.
        val toolEvent = HostAgentToolEvent(
            id = "call-1",
            toolName = "web_search",
            status = "done",
            resultSummary = "Found 3 docs",
            error = false,
        )
        val streamingState = ChatUiState(
            conversationId = convId,
            messages = listOf(
                ConversationMessage(
                    id = userMsgId,
                    conversationId = convId,
                    role = ChatRole.user,
                    text = "Check the status",
                    createdAt = 1000L,
                )
            ),
            processingState = ProcessingState.Streaming,
            currentResponse = "All checks passed.",
            activeResponseId = "resp-1",
            activeTurnId = turnId,
            activeResponseStartedAt = 2000L,
            thinking = "First verify the tool result, then summarize.",
            thinkingFinished = true,
            toolEvents = listOf(toolEvent),
        )

        val recovering = streamingState.copy(processingState = ProcessingState.AwaitingRecovery,
            pendingCommandId = "pending-1", error = "retry")
        val dismissed = recovering.dismissingDisplayedError(recovering)
        assertEquals(null, dismissed.error)
        assertTrue(dismissed.processingState.blocksInput)
        assertEquals(recovering.pendingCommandId, dismissed.pendingCommandId)
        assertEquals(recovering.activeTurnId, dismissed.activeTurnId)
        assertEquals(recovering.currentResponse, dismissed.currentResponse)

        val completedState = completeV2TurnState(
            state = streamingState,
            convId = convId,
            resolvedSessionId = "remote-session-99",
            eventFinalText = "All checks passed.",
            fallbackResponseId = "fallback-resp",
            fallbackStartedAt = 3000L,
        )

        assertEquals(ProcessingState.Idle, completedState.processingState)
        assertEquals("remote-session-99", completedState.v2SessionId)
        assertTrue(completedState.thinking.isEmpty())
        assertTrue(completedState.toolEvents.isEmpty())

        val assistantMsg = completedState.messages.last { it.role == ChatRole.assistant }
        assertEquals("resp-1", assistantMsg.id)
        assertEquals("All checks passed.", assistantMsg.text)
        assertEquals(
            "First verify the tool result, then summarize.",
            decodeAgentThinkingFromMeta(assistantMsg.meta),
        )
        val decodedTools = decodeHostToolEventsFromMeta(assistantMsg.meta)
        assertEquals(1, decodedTools.size)
        assertEquals("call-1", decodedTools[0].id)
        assertEquals("web_search", decodedTools[0].toolName)
        assertEquals("done", decodedTools[0].status)
        assertEquals("Found 3 docs", decodedTools[0].resultSummary)
    }

    // BUG-09: Failed V2 cancel HTTP call must still reset processingState to Idle.
    @Test
    fun v2CancelHttpFailureStillResetsProcessingStateToIdle() = runBlocking {
        val convId = "conv-cancel-1"
        val stateFlow = MutableStateFlow(
            ChatUiState(
                conversationId = convId,
                processingState = ProcessingState.Streaming,
                pendingUserQuestion = V2UserQuestionPrompt(
                    requestId = "q-1",
                    conversationId = convId,
                    question = "Proceed?",
                ),
            )
        )

        cancelV2GenerationWithIdleReset(
            convId = convId,
            stateFlow = stateFlow,
            cancelRemote = { throw IOException("Connection reset by peer") },
        )

        assertEquals(ProcessingState.Idle, stateFlow.value.processingState)
        assertNull(stateFlow.value.pendingUserQuestion)
        assertEquals("Connection reset by peer", stateFlow.value.error)
    }

    private fun generateSelfSignedCertificate(expired: Boolean): X509Certificate {
        val tempDir = Files.createTempDirectory("nola-cert-test").toFile()
        val keystoreFile = File(tempDir, "test.p12")
        try {
            val keytool = File(System.getProperty("java.home"), "bin/keytool").absolutePath
            val cmd = mutableListOf(
                keytool,
                "-genkeypair",
                "-alias", "nola-test",
                "-keyalg", "RSA",
                "-keysize", "2048",
                "-storetype", "PKCS12",
                "-keystore", keystoreFile.absolutePath,
                "-storepass", "changeit",
                "-dname", "CN=192.168.1.42, O=Nola Test",
                "-validity", "1",
            )
            if (expired) {
                cmd += listOf("-startdate", "-5d")
            }
            val process = ProcessBuilder(cmd)
                .redirectErrorStream(true)
                .start()
            val output = process.inputStream.bufferedReader().readText()
            val exitCode = process.waitFor()
            assertEquals("keytool failed: $output", 0, exitCode)

            val ks = KeyStore.getInstance("PKCS12")
            keystoreFile.inputStream().use { ks.load(it, "changeit".toCharArray()) }
            return ks.getCertificate("nola-test") as X509Certificate
        } finally {
            tempDir.deleteRecursively()
        }
    }

    private fun sha256Hex(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256")
            .digest(bytes)
            .joinToString("") { "%02x".format(it) }
}

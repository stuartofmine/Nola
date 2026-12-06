// SPDX-License-Identifier: Apache-2.0
package com.nola

import com.nola.core.AgentCoreNative
import com.nola.core.AndroidAgentPermissionAction
import com.nola.core.AndroidAgentPermissionMode
import com.nola.core.AndroidAgentPermissionRequest
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.ApplicationSubmissionJournal
import com.nola.data.local.db.entity.ExecutionResultEntity
import com.nola.data.local.db.entity.ScheduledActionEntity
import com.nola.data.remote.api.FrozenRemoteSubmission
import com.nola.data.remote.api.PinnedCertificateTrustManager
import com.nola.data.remote.api.RemoteRunKey
import com.nola.data.remote.api.RemoteRunRecovery
import com.nola.data.remote.api.RemoteSubmissionIdentity
import com.nola.data.remote.api.RemoteSubmissionPhase
import com.nola.data.remote.api.RemoteSubmissionReceipt
import com.nola.data.remote.api.WebHostApiServiceImpl
import com.nola.data.remote.api.WebHostHttpClientFactory
import com.nola.data.remote.api.buildWebHostAgentRequestBody
import com.nola.data.remote.api.decodeRemoteRunObservation
import com.nola.data.remote.api.isLocalOrPrivateWebHost
import com.nola.data.remote.api.prepareBoundAgentStreamPayload
import com.nola.data.remote.api.preparePairedSubmission
import com.nola.data.remote.api.remoteResumeRequest
import com.nola.data.remote.dto.VerifiedHostTransport
import com.nola.data.remote.mobile_crypto.EncryptedEnvelope
import com.nola.data.remote.mobile_crypto.MobileCrypto
import com.nola.data.remote.sse.SseClient
import com.nola.data.remote.sse.SseEvent
import com.nola.data.remote.sse.SseStatusException
import com.nola.data.repository.ModelConnectionRepository
import com.nola.data.repository.ScheduledActionRepository
import com.nola.domain.model.ChatMemoryProfile
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.domain.model.HostAgentPermissionRequest
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.model.ModelAttachment
import com.nola.domain.model.ModelExecutionCapabilities
import com.nola.domain.model.ModelInput
import com.nola.domain.model.ProcessingState
import com.nola.domain.model.decodeAgentThinkingFromMeta
import com.nola.domain.model.decodeHostToolEventsFromMeta
import com.nola.domain.model.providerMessages
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.llm.LlmRequestException
import com.nola.llm.LlmStreamEvent
import com.nola.llm.local.DeviceModelStore
import com.nola.llm.local.LocalModelDownloadSource
import com.nola.llm.provider.OpenAiProvider
import com.nola.ui.components.HostToolVisualKind
import com.nola.ui.components.MarkdownBlock
import com.nola.ui.components.formatLiveThinkingPreview
import com.nola.ui.components.isSafeHttpLinkDestination
import com.nola.ui.components.normalizeLatexForMarkwon
import com.nola.ui.components.parseMarkdownBlocks
import com.nola.ui.components.resolveHostToolVisualKind
import com.nola.ui.components.stabilizeStreamingMarkdownTail
import com.nola.ui.screen.activity.resolveActivityDisplayTitle
import com.nola.ui.screen.chat.ANDROID_EXPERT_STANDARD_TOOLS
import com.nola.ui.screen.chat.ARTIFACT_TEXT_PREVIEW_MAX_BYTES
import com.nola.ui.screen.chat.ARTIFACT_TEXT_TRUNCATION_NOTICE
import com.nola.ui.screen.chat.AndroidChatAttachment
import com.nola.ui.screen.chat.AndroidInlinePreviewRequest
import com.nola.ui.screen.chat.AttachmentPreviewTarget
import com.nola.ui.screen.chat.ChatPermissionSession
import com.nola.ui.screen.chat.ChatUiState
import com.nola.ui.screen.chat.ChatViewModel
import com.nola.ui.screen.chat.CompactionSourceStatus
import com.nola.ui.screen.chat.ConversationDraftRepository
import com.nola.ui.screen.chat.ConversationInspector
import com.nola.ui.screen.chat.LaunchedAgentPermissionTracker
import com.nola.ui.screen.chat.ToolStatusVisualKind
import com.nola.ui.screen.chat.V2StreamDeltaCoalescer
import com.nola.ui.screen.chat.V2UserQuestionPrompt
import com.nola.ui.screen.chat.canPreviewAttachmentUri
import com.nola.ui.screen.chat.cancelV2GenerationWithIdleReset
import com.nola.ui.screen.chat.completeV2TurnState
import com.nola.ui.screen.chat.dismissingDisplayedError
import com.nola.ui.screen.chat.enqueueV2UserQuestion
import com.nola.ui.screen.chat.isExternalAnswerSource
import com.nola.ui.screen.chat.isImagePreviewUri
import com.nola.ui.screen.chat.loadAttachmentPreviewText
import com.nola.ui.screen.chat.pendingPermissionNavigation
import com.nola.ui.screen.chat.projectV2ExpertReply
import com.nola.ui.screen.chat.resolveAttachmentPreviewTarget
import com.nola.ui.screen.chat.resolveToolStatusVisualKind
import com.nola.ui.screen.chat.restoreFailedHostPermissionIfCurrent
import com.nola.ui.screen.chat.submitV2UserQuestionResponse
import com.nola.ui.screen.chat.toggleInspector
import com.nola.ui.screen.chat.visibleMessageDisplayText
import com.nola.ui.screen.home.DataSourcesUiOperations
import com.nola.ui.screen.home.DataSourcesViewModel
import com.nola.ui.screen.home.TodayPendingResponseReader
import com.nola.ui.screen.intelligence.IntelligenceEntryKind
import com.nola.ui.screen.intelligence.IntelligenceUiState
import com.nola.ui.screen.intelligence.applyMemoryMutation
import com.nola.ui.screen.intelligence.deleteIntelligenceEntry
import com.nola.ui.screen.models.isDirectGgufUrlQuery
import com.nola.ui.screen.models.parseHuggingFaceGgufSearchResponse
import com.nola.ui.screen.models.parseModelScopeGgufSearchResponse
import com.nola.ui.screen.models.parseModelScopeRepoFilesResponse
import com.nola.ui.screen.scheduled.ScheduledActionsViewModel
import com.nola.ui.screen.scheduled.scheduleFrequencyLabelRes
import com.nola.ui.screen.settings.parseSoftwareUpdateSnapshot
import io.ktor.client.HttpClient
import io.ktor.client.call.body
import io.ktor.client.engine.cio.CIO
import io.ktor.client.request.get
import java.io.BufferedWriter
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.io.OutputStreamWriter
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.file.Files
import java.nio.file.attribute.PosixFilePermissions
import java.security.KeyStore
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/**
 * Consolidated executable behavioral contract suite for Android client logic:
 * chat permissions/streaming/questions/drafts, Markdown/LaTeX/preview rendering,
 * non-chat ViewModels & parsers, TLS pinning, loopback HTTP SSE, and live/JNI E2E.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class AndroidBehaviorContractsTest {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }

    companion object {
        @Volatile
        private var jniLoaded = false

        @Synchronized
        private fun ensureJniLoaded() {
            if (jniLoaded) return
            val jniLibPath = requireNotNull(System.getProperty("nola.test.modelPrivacyLibrary")) {
                "Expected nola.test.modelPrivacyLibrary system property from Gradle test task"
            }
            assertTrue("Expected compiled JNI library at $jniLibPath", File(jniLibPath).isFile)
            System.load(jniLibPath)
            assertEquals("Expected NolaCore Application ABI version 1", 1, AgentCoreNative.nativeApplicationAbiVersion())
            assertEquals("Expected NolaCore Application protocol version 1", 1, AgentCoreNative.nativeApplicationProtocolVersion())
            jniLoaded = true
        }
    }

    // -------------------------------------------------------------------------
    // 1. Chat Permissions, User Questions, Streaming & Draft State
    // -------------------------------------------------------------------------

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

        val takenA = session.takeDeviceToolRequest("req-a")
        assertEquals("req-a", takenA?.id)
        assertEquals("calendar_read", takenA?.toolName)
        assertFalse(session.hasDeviceToolRequest("req-a"))
        assertTrue(session.hasDeviceToolRequest("req-b"))

        val takenB = session.takeDeviceToolRequest("req-b")
        assertEquals("req-b", takenB?.id)
        assertEquals("files_read", takenB?.toolName)
        assertTrue(session.deviceToolRequests().isEmpty())
    }

    @Test
    fun launchedAgentPermissionTrackerSurvivesRecreationAndGuardsDuplicateLaunch() {
        val tracker = LaunchedAgentPermissionTracker()
        val docAction = AndroidAgentPermissionAction.OpenDocument(requestId = "perm-1", write = true)

        assertTrue(tracker.beginLaunch(docAction))
        assertFalse(tracker.beginLaunch(docAction))
        assertEquals(docAction, tracker.current())

        assertNull(tracker.consume(AndroidAgentPermissionAction.PickVisualMedia::class.java))
        assertEquals(docAction, tracker.current())

        val consumed = tracker.consume(AndroidAgentPermissionAction.OpenDocument::class.java)
        assertEquals(docAction, consumed)
        assertNull(tracker.current())
    }

    @Test
    fun v2ExpertRepliesProjectAndTurnCompletionPreservesThinkingAndToolMeta() {
        val convId = "conv-v2-1"
        val userMsgId = "user-msg-1"
        val turnId = "turn-1"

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

        val recovering = streamingState.copy(
            processingState = ProcessingState.AwaitingRecovery,
            pendingCommandId = "pending-1",
            error = "retry",
        )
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

    @Test
    fun v2StreamDeltaCoalescerFlushesFirstTokenAndBatchesRapidDeltas() = runBlocking {
        var fakeClockMs = 1_000L
        val coalescer = V2StreamDeltaCoalescer(cadenceMs = 28L, clockMs = { fakeClockMs })
        val stateFlow = MutableStateFlow(ChatUiState(conversationId = "conv-stream"))
        var emissionCount = 0
        val collector = launch {
            stateFlow.collect { emissionCount += 1 }
        }
        delay(20)
        val baselineEmissions = emissionCount

        coalescer.appendReasoning("Think", this, stateFlow)
        assertEquals("Think", stateFlow.value.thinking)
        assertFalse(stateFlow.value.thinkingFinished)

        fakeClockMs += 5L
        coalescer.appendReasoning("ing", this, stateFlow)
        fakeClockMs += 5L
        coalescer.appendReasoning("...", this, stateFlow)
        assertEquals("Think", stateFlow.value.thinking)

        fakeClockMs += 5L
        coalescer.appendText("Hello", this, stateFlow)
        assertEquals("Thinking...", stateFlow.value.thinking)
        assertEquals("Hello", stateFlow.value.currentResponse)
        assertTrue(stateFlow.value.thinkingFinished)

        fakeClockMs += 4L
        coalescer.appendText(" ", this, stateFlow)
        fakeClockMs += 4L
        coalescer.appendText("world", this, stateFlow)
        fakeClockMs += 4L
        coalescer.appendText("!", this, stateFlow)
        assertEquals("Hello", stateFlow.value.currentResponse)

        coalescer.flush(stateFlow)
        assertEquals("Hello world!", stateFlow.value.currentResponse)

        delay(20)
        val deltaEmissions = emissionCount - baselineEmissions
        assertTrue("Expected coalesced emissions <= 4, got $deltaEmissions", deltaEmissions <= 4)
        collector.cancel()
    }

    @Test
    fun pendingPermissionNavigationAccountsForAllOptionalHeadersAndV2Cards() {
        val convId = "conv-nav-1"
        val hostPerm = HostAgentPermissionRequest(
            allowConversation = true,
            id = "perm-1",
            toolName = "run_shell",
            args = emptyMap(),
            reason = "Run tests",
            message = "Allow run_shell?",
            sessionId = convId,
            safeReviewText = "run_shell: gradlew test",
        )
        val rejectedAction = RemoteSubmissionReceipt(
            identity = RemoteSubmissionIdentity(
                sourceHostId = "host-1",
                clientId = "client-1",
                conversationId = convId,
                submissionId = "sub-1",
                userMessageId = "u-1",
                assistantMessageId = "a-1",
            ),
            requestDigest = "digest",
            phase = RemoteSubmissionPhase.Rejected,
            admission = null,
            rejectionCode = "rejected",
            wire = JsonObject(emptyMap()),
        )
        val surfaces = listOf(
            JsonObject(mapOf("surface_id" to JsonPrimitive("s-1"))),
            JsonObject(mapOf("surface_id" to JsonPrimitive("s-2"))),
        )
        val question = V2UserQuestionPrompt(
            requestId = "q-1",
            conversationId = convId,
            question = "Which branch?",
        )

        val stateWithAllOptionalItems = ChatUiState(
            conversationId = convId,
            processingState = ProcessingState.Streaming,
            compactionSourceStatus = CompactionSourceStatus.Loading,
            rejectedQueuedUiAction = rejectedAction,
            v2CompactionSummary = "Compacted 12 messages",
            v2UiSurfaces = surfaces,
            pendingUserQuestions = listOf(question),
            pendingUserQuestion = question,
            pendingPermissionRequests = listOf(hostPerm),
            permissionRequest = hostPerm,
        )

        val target = stateWithAllOptionalItems.pendingPermissionNavigation(
            messageCount = 3,
            hasUiSurfaceFailure = true,
        )
        assertNotNull(target)
        assertEquals(10, target!!.itemIndex)
        assertEquals("host_permission_perm-1", target.itemKey)
        assertEquals(1, target.count)
        assertEquals("run_shell", target.toolName)

        // When inline A2UI surfaces are rendered inside message bubbles, only docked surfaces occupy
        // top-level LazyColumn slots before the permission card.
        val dockedTarget = stateWithAllOptionalItems.pendingPermissionNavigation(
            messageCount = 3,
            hasUiSurfaceFailure = true,
            dockedV2SurfaceCount = 1,
        )
        assertNotNull(dockedTarget)
        assertEquals(9, dockedTarget!!.itemIndex)

        val localPerm = AndroidAgentPermissionRequest(
            allowConversation = false,
            requestId = "local-1",
            callId = "call-1",
            toolName = "pick_file",
            capability = "files",
            authorization = "agent_approval",
            allowsInstruction = false,
            rationale = "Select file",
            scope = "file",
        )
        val minimalEmptyIdleState = ChatUiState(
            conversationId = "conv-other",
            processingState = ProcessingState.Idle,
            rejectedQueuedUiAction = rejectedAction,
            agentPermissionRequest = localPerm,
        )
        val localTarget = minimalEmptyIdleState.pendingPermissionNavigation(
            messageCount = 0,
            hasUiSurfaceFailure = false,
        )
        assertNotNull(localTarget)
        assertEquals(1, localTarget!!.itemIndex)
        assertEquals("local_agent_permission_local-1", localTarget.itemKey)
    }

    @Test
    fun v2UserQuestionsQueueConcurrentlyAndRecoverFromMissingConfigOrFailure() = runBlocking {
        val convId = "conv-q-1"
        val q1 = V2UserQuestionPrompt(
            requestId = "q-1",
            conversationId = convId,
            question = "First question?",
            options = listOf("Yes", "No"),
        )
        val q2 = V2UserQuestionPrompt(
            requestId = "q-2",
            conversationId = convId,
            question = "Second question?",
        )

        var state = ChatUiState(
            conversationId = convId,
            v2SessionId = "v2-sess-1",
            processingState = ProcessingState.Idle,
        )
        state = enqueueV2UserQuestion(state, q1)
        state = enqueueV2UserQuestion(state, q2)

        assertEquals(2, state.userQuestionQueue.size)
        assertEquals(q1, state.pendingUserQuestion)
        assertEquals(listOf(q1, q2), state.pendingUserQuestions)

        val stateFlow = MutableStateFlow(state.copy(processingState = ProcessingState.Idle))

        submitV2UserQuestionResponse(
            requestId = "q-1",
            answer = "Yes",
            stateFlow = stateFlow,
            hasConfiguration = false,
            missingConfigMessage = "Web Host is not configured",
            fallbackErrorMessage = "Agent error",
            submitRemote = { _, _, _ -> error("Should not be called without config") },
        )
        assertNull(stateFlow.value.submittingUserQuestionId)
        assertEquals(ProcessingState.Idle, stateFlow.value.processingState)
        assertEquals("Web Host is not configured", stateFlow.value.error)
        assertEquals(2, stateFlow.value.userQuestionQueue.size)
        assertEquals(q1, stateFlow.value.pendingUserQuestion)

        submitV2UserQuestionResponse(
            requestId = "q-1",
            answer = "Yes",
            stateFlow = stateFlow,
            hasConfiguration = true,
            missingConfigMessage = "Web Host is not configured",
            fallbackErrorMessage = "Agent error",
            submitRemote = { _, _, _ -> throw IOException("Host unreachable") },
        )
        assertNull(stateFlow.value.submittingUserQuestionId)
        assertEquals(ProcessingState.Idle, stateFlow.value.processingState)
        assertEquals("Host unreachable", stateFlow.value.error)
        assertEquals(listOf(q1, q2), stateFlow.value.userQuestionQueue)
        assertEquals(q1, stateFlow.value.pendingUserQuestion)

        var submittedArgs: Triple<String, String, String?>? = null
        submitV2UserQuestionResponse(
            requestId = "q-1",
            answer = "Yes",
            stateFlow = stateFlow,
            hasConfiguration = true,
            missingConfigMessage = "Web Host is not configured",
            fallbackErrorMessage = "Agent error",
            submitRemote = { targetConv, reqId, ans ->
                assertEquals("q-1", stateFlow.value.submittingUserQuestionId)
                submittedArgs = Triple(targetConv, reqId, ans)
            },
        )
        assertEquals(Triple("v2-sess-1", "q-1", "Yes"), submittedArgs)
        assertNull(stateFlow.value.submittingUserQuestionId)
        assertNull(stateFlow.value.error)
        assertEquals(listOf(q2), stateFlow.value.userQuestionQueue)
        assertEquals(q2, stateFlow.value.pendingUserQuestion)
    }

    @Test
    fun failedHostPermissionWithNullSessionIdRestoresForCurrentConversationOnly() {
        val convId = "conv-perm-1"
        val requestWithNullSession = HostAgentPermissionRequest(
            allowConversation = true,
            id = "perm-null-session",
            toolName = "write_file",
            args = emptyMap(),
            reason = "Save patch",
            message = "Allow write_file?",
            sessionId = null,
            safeReviewText = "write_file: Main.kt",
        )
        val permissionSession = ChatPermissionSession()
        val stateFlow = MutableStateFlow(
            ChatUiState(
                conversationId = convId,
                v2SessionId = "v2-remote-42",
                processingState = ProcessingState.Streaming,
            )
        )

        val restoredCurrent = restoreFailedHostPermissionIfCurrent(
            stateFlow = stateFlow,
            permissionSession = permissionSession,
            request = requestWithNullSession,
            targetConversationId = "v2-remote-42",
            ownerConversationId = convId,
            errorMessage = "HTTP 503",
        )
        assertTrue(restoredCurrent)
        assertEquals(requestWithNullSession, stateFlow.value.permissionRequest)
        assertEquals(listOf(requestWithNullSession), stateFlow.value.pendingPermissionRequests)
        assertEquals("HTTP 503", stateFlow.value.error)

        val otherSession = ChatPermissionSession()
        val switchedStateFlow = MutableStateFlow(
            ChatUiState(
                conversationId = "conv-other-2",
                v2SessionId = "v2-remote-42",
                processingState = ProcessingState.Idle,
            )
        )
        val restoredOther = restoreFailedHostPermissionIfCurrent(
            stateFlow = switchedStateFlow,
            permissionSession = otherSession,
            request = requestWithNullSession,
            targetConversationId = "v2-remote-42",
            ownerConversationId = convId,
            errorMessage = "HTTP 503",
        )
        assertFalse(restoredOther)
        assertNull(switchedStateFlow.value.permissionRequest)
        assertTrue(switchedStateFlow.value.pendingPermissionRequests.isEmpty())
        assertNull(switchedStateFlow.value.error)
    }

    @Test
    fun visibleMessageDisplayTextStripsRawAttachmentXmlForUserMessages() {
        val rawWithXml = "Please summarize this file.\n<attachment name=\"notes.txt\">secret raw payload</attachment>"
        val userMessage = ConversationMessage(
            id = "m-user-1",
            conversationId = "c-1",
            role = ChatRole.user,
            text = rawWithXml,
            meta = mapOf("nola.displayMessage" to "Please summarize this file."),
        )
        assertEquals("Please summarize this file.", visibleMessageDisplayText(userMessage))

        val plainUserMessage = ConversationMessage(
            id = "m-user-2",
            conversationId = "c-1",
            role = ChatRole.user,
            text = "Hello Nola",
        )
        assertEquals("Hello Nola", visibleMessageDisplayText(plainUserMessage))

        val assistantMessage = ConversationMessage(
            id = "m-assistant-1",
            conversationId = "c-1",
            role = ChatRole.assistant,
            text = "Here is the summary.",
        )
        assertEquals("Here is the summary.", visibleMessageDisplayText(assistantMessage))
    }

    @Test
    fun sharedDraftAttachmentIsRemovedOnlyAfterTheLastOwnerDropsIt() = runBlocking {
        val root = Files.createTempDirectory("draft-attachments").toFile()
        try {
            val repository = ConversationDraftRepository(root, "nola")
            val attachment = AndroidChatAttachment(
                name = "notes.txt",
                typeLabel = "text",
                sizeBytes = 3,
                content = "draft-only-content",
                extractionLabel = "text",
                contentDigest = "a",
                uri = "content://nola/chat_attachments/test",
                mimeType = "text/plain",
            )
            val snapshot = ConversationDraftRepository.Snapshot(attachments = listOf(attachment))
            repository.conditionalSave("conversation:first", snapshot)
            repository.conditionalSave("conversation:second", snapshot)
            repository.remove("conversation:first")
            assertEquals(listOf(attachment), repository.load("conversation:second")?.attachments)
            repository.conditionalSave("conversation:second", snapshot.copy(attachments = emptyList()))
            assertFalse(root.listFiles().orEmpty().any { it.isFile && it.readText().contains(attachment.content) })
        } finally {
            root.deleteRecursively()
        }
    }

    @Test
    fun expertEditorStandardToolsUseCanonicalRustCoreNames() {
        assertTrue("bash" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertTrue("git" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertTrue("skill_load" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertFalse("run_shell" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertFalse("git_diff" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertFalse("skill_invoke" in ANDROID_EXPERT_STANDARD_TOOLS)
    }

    // -------------------------------------------------------------------------
    // 2. Markdown, LaTeX, Reasoning Tail & Inline Attachment Preview
    // -------------------------------------------------------------------------

    @Test
    fun normalizeLatexPreservesCurrencyAndShellVarsWhileKeepingRealMath() {
        val currencySamples = listOf(
            "Plans cost $10/mo or $100/yr depending on seats.",
            "Budget range is $10 to $100 per person.",
            "Pricing: $10-$20 (or $50/$100 annually).",
            "Total was $5.00, saved $2.50 today.",
            "Escaped \\\$x + y\\\$ stays literal.",
        )
        for (sample in currencySamples) {
            val result = normalizeLatexForMarkwon(sample)
            assertEquals("Currency prose was corrupted: $result", sample, result)
        }

        val shellSamples = listOf(
            "Path is \$HOME/\$USER right now.",
            "Braced \${HOME}/\${USER} path.",
            "Export PATH=\$PATH:\$HOME/bin.",
            "Nested \$HOME/bin/\$USER/tools.",
            "Adjacent \$HOME\$USER variables.",
            "Inline code `\$x + y\$` stays verbatim.",
        )
        for (sample in shellSamples) {
            val result = normalizeLatexForMarkwon(sample)
            assertEquals("Shell/code prose was corrupted: $result", sample, result)
        }

        val mixed = normalizeLatexForMarkwon("Price is $10 and formula is \$x + y = 10\$.")
        assertEquals("Price is $10 and formula is \$\$x + y = 10\$\$.", mixed)

        assertEquals("Energy \$\$E = mc^2\$\$ holds.", normalizeLatexForMarkwon("Energy \$E = mc^2\$ holds."))
        assertEquals("Fraction \$\$\\frac{1}{2}\$\$ value", normalizeLatexForMarkwon("Fraction \$\\frac{1}{2}\$ value"))
        assertEquals("令\$\$x=1\$\$且\$\$y=2\$\$成立", normalizeLatexForMarkwon("令\$x=1\$且\$y=2\$成立"))
        assertEquals("The \$\$n\$\$-th element", normalizeLatexForMarkwon("The \$n\$-th element"))
        assertEquals("Inline \$\$a + b\$\$ end", normalizeLatexForMarkwon("Inline \\(a + b\\) end"))
    }

    @Test
    fun cjkLatexNormalizationAndMarkdownBlocksPreserveCjkFencedCodeAndGfmTables() {
        val richMarkdown = """
            # 残差分解与指标对比

            行内公式：${'$'}S_A = \lambda \cdot S_B + (\text{一小坨残差})${'$'}，以及纯数学公式 ${'$'}E = mc^2${'$'}。

            \[
            S_A = \lambda \cdot S_B + (\text{一小坨残差})
            \]

            纯符号块公式：\[x^2 + y^2 = r^2\]

            ```kotlin
            // Fenced code must keep regex escapes \[0-9\] and \(group\) untouched
            val regex = Regex("\\[0-9\\]+\\(group\\)")
            val env = "${'$'}HOME/nola"
            ```

            | 模块 | 延迟 (ms) | 状态 |
            | --- | --- | --- |
            | 推理引擎 | 42 | 正常 |
            | 渲染管线 | 11 | 通过 |
        """.trimIndent()

        val normalized = normalizeLatexForMarkwon(richMarkdown)

        assertTrue("CJK residual phrase must survive normalization: $normalized", normalized.contains("一小坨残差"))
        assertTrue("Unicode lambda and cdot must appear: $normalized", normalized.contains("λ") && normalized.contains("·"))
        assertFalse("Raw \\text{ command must not leak: $normalized", normalized.contains("\\text{"))
        assertTrue("Pure inline math must normalize to $$...$$: $normalized", normalized.contains("\$\$E = mc^2\$\$"))
        assertTrue("Pure display math must normalize to $$...$$: $normalized", normalized.contains("\$\$x^2 + y^2 = r^2\$\$"))
        assertTrue(
            "Fenced code regex escapes must not be mangled into $$: $normalized",
            normalized.contains("""val regex = Regex("\\[0-9\\]+\\(group\\)")"""),
        )
        assertTrue("Fenced code dollar expression must remain intact: $normalized", normalized.contains("""val env = "${'$'}HOME/nola""""))

        val blocks = parseMarkdownBlocks(richMarkdown)
        assertTrue("Expected Heading block", blocks.any { it is MarkdownBlock.Heading && it.text == "残差分解与指标对比" })
        val codeBlock = blocks.filterIsInstance<MarkdownBlock.CodeBlock>().singleOrNull()
        assertNotNull("Expected single CodeBlock", codeBlock)
        assertEquals("kotlin", codeBlock!!.language)
        assertTrue(codeBlock.code.contains("Regex"))

        val table = blocks.filterIsInstance<MarkdownBlock.Table>().singleOrNull()
        assertNotNull("Expected single GFM Table block", table)
        assertEquals(listOf("模块", "延迟 (ms)", "状态"), table!!.header)
        assertEquals(2, table.rows.size)
        assertEquals(listOf("推理引擎", "42", "正常"), table.rows[0])
        assertEquals(listOf("渲染管线", "11", "通过"), table.rows[1])

        assertEquals("正在输出 **加粗中文**", stabilizeStreamingMarkdownTail("正在输出 **加粗中文"))
        assertEquals("行内代码 `val x = 1`", stabilizeStreamingMarkdownTail("行内代码 `val x = 1"))
    }

    @Test
    fun liveReasoningPreviewStrictlyBounds240LinesAndTracksRollingTail() {
        for (totalLines in listOf(40, 120, 240)) {
            val reasoning = (1..totalLines).joinToString("\n") { idx ->
                "第 $idx 步 / Step $idx: 检查上下文几何布局与残差收敛状态。"
            }
            val live = formatLiveThinkingPreview(reasoning, finished = false)
            val liveLines = live.lines()
            assertTrue("Live reasoning preview must be bounded to <= 19 lines, got ${liveLines.size}", liveLines.size <= 19)
            assertTrue("Live reasoning preview must stay within bounded char budget, got ${live.length}", live.length <= 2405)
            assertTrue("Live preview must start with ellipsis indicator", live.startsWith("…\n"))
            assertTrue("Live preview must display trailing line $totalLines", live.contains("第 $totalLines 步 / Step $totalLines:"))
            assertFalse("Live preview must roll past line 1 once > 18 lines", live.contains("第 1 步 / Step 1:"))
            assertFalse("Live preview must roll past line ${totalLines - 18}", live.contains("第 ${totalLines - 18} 步 / Step ${totalLines - 18}:"))

            val full = formatLiveThinkingPreview(reasoning, finished = true)
            assertTrue(full.contains("第 1 步 / Step 1:"))
            assertTrue(full.contains("第 $totalLines 步 / Step $totalLines:"))
        }

        val singleHugeLine = "推理片段_".repeat(1_000) + "TAIL_SENTINEL_中文结尾"
        val boundedSingle = formatLiveThinkingPreview(singleHugeLine, finished = false)
        assertTrue("Single huge line must stay bounded, got ${boundedSingle.length}", boundedSingle.length <= 2405)
        assertTrue("Single huge line must show trailing sentinel", boundedSingle.contains("TAIL_SENTINEL_中文结尾"))
        assertTrue("Single huge line must carry ellipsis prefix", boundedSingle.startsWith("…"))
    }

    @Test
    fun markwonLinkSchemeGuardAllowsOnlyHttpAndHttps() {
        assertTrue(isSafeHttpLinkDestination("https://example.com/docs"))
        assertTrue(isSafeHttpLinkDestination("http://example.com"))
        assertTrue(isSafeHttpLinkDestination("  HTTPS://EXAMPLE.COM/path?q=1  "))

        assertFalse(isSafeHttpLinkDestination("javascript:alert(1)"))
        assertFalse(isSafeHttpLinkDestination("file:///etc/passwd"))
        assertFalse(isSafeHttpLinkDestination("data:text/html,<script>alert(1)</script>"))
        assertFalse(isSafeHttpLinkDestination("intent://scan/#Intent;end"))
        assertFalse(isSafeHttpLinkDestination("tel:+1234567890"))
        assertFalse(isSafeHttpLinkDestination("mailto:test@example.com"))
        assertFalse(isSafeHttpLinkDestination("http:missing-slashes"))
        assertFalse(isSafeHttpLinkDestination(""))
        assertFalse(isSafeHttpLinkDestination("relative/path"))
    }

    @Test
    fun isImagePreviewUriMatchesAllImageExtensionsCaseInsensitivelyAndRejectsNonImages() {
        val imageUris = listOf(
            "file:///tmp/chart.png",
            "file:///tmp/CHART.PNG?width=800&token=abc",
            "file:///tmp/photo.jpg",
            "file:///tmp/Photo.JPG#preview",
            "file:///tmp/scan.jpeg?v=2",
            "file:///tmp/diagram.webp?size=large",
            "file:///tmp/anim.GIF?loop=1",
            "file:///tmp/raw.bmp",
            "file:///tmp/iphone_shot.heic",
            "file:///tmp/IPHONE_SHOT.HeIc?download=0",
            "content://com.nola.docs/media/frame.HEIF?quality=high",
        )
        for (uri in imageUris) {
            assertTrue("Expected image URI recognized: $uri", isImagePreviewUri(uri, mimeType = null))
        }
        assertTrue(isImagePreviewUri("content://com.nola.provider/document/42", "image/heic"))
        assertTrue(isImagePreviewUri("content://com.nola.provider/document/43", "IMAGE/PNG"))

        val nonImageUris = listOf(
            "file:///tmp/notes.txt",
            "file:///tmp/Main.kt?line=12",
            "file:///tmp/spec.pdf?page=3",
            "file:///tmp/payload.bin",
            "file:///tmp/archive.png.txt",
            "content://com.nola.provider/document/99",
            "",
        )
        for (uri in nonImageUris) {
            assertFalse("Expected non-image URI rejected: $uri", isImagePreviewUri(uri, mimeType = null))
        }
        assertFalse(isImagePreviewUri("file:///tmp/readme.txt", "text/plain"))
        assertFalse(isImagePreviewUri("file:///tmp/report.pdf", "application/pdf"))
        assertFalse(isImagePreviewUri("file:///tmp/data.bin", "application/octet-stream"))
    }

    @Test
    fun loadAttachmentPreviewTextHandlesUtf8CjkBoundedTruncationBinaryRejectionAndMissingFiles() = runBlocking {
        val sandbox = createPrivateTempDir("nola-android-inline-preview-")
        try {
            val smallCode = File(sandbox, "中文分析_sample.kt")
            val smallContent = buildString {
                appendLine("// 模块说明：局部残差分析")
                appendLine("fun computeResidual(a: Double, b: Double): Double = a - 0.5 * b")
                append("println(\"结果验证：通过 ✓\")")
            }
            smallCode.writeText(smallContent, Charsets.UTF_8)

            assertEquals(smallContent, loadAttachmentPreviewText(null, smallCode.absolutePath, "text/x-kotlin"))
            assertEquals(smallContent, loadAttachmentPreviewText(null, smallCode.toURI().toString(), null))

            val oversizedFile = File(sandbox, "oversized_trace.log")
            val lineUnit = "LOG-ENTRY 中文日志行 payload=0123456789abcdef 状态正常\n"
            val unitBytes = lineUnit.toByteArray(Charsets.UTF_8).size
            val repeatCount = (260 * 1024) / unitBytes + 1
            oversizedFile.outputStream().buffered().use { out ->
                repeat(repeatCount) { idx ->
                    out.write("[$idx] $lineUnit".toByteArray(Charsets.UTF_8))
                }
            }
            assertTrue("Fixture must exceed 256 KB", oversizedFile.length() > 256 * 1024)

            val previewText = requireNotNull(loadAttachmentPreviewText(null, oversizedFile.toURI().toString(), "text/plain"))
            assertTrue(previewText.endsWith(ARTIFACT_TEXT_TRUNCATION_NOTICE))
            assertTrue(previewText.startsWith("[0] LOG-ENTRY 中文日志行"))
            assertFalse(previewText.contains("[${repeatCount - 1}]"))
            val bodyWithoutNotice = previewText.removeSuffix(ARTIFACT_TEXT_TRUNCATION_NOTICE)
            val bodyBytes = bodyWithoutNotice.toByteArray(Charsets.UTF_8).size
            assertTrue(bodyBytes <= ARTIFACT_TEXT_PREVIEW_MAX_BYTES)
            assertTrue(bodyBytes >= ARTIFACT_TEXT_PREVIEW_MAX_BYTES - 8)
            assertFalse(bodyWithoutNotice.contains('\uFFFD'))

            val pngBytes = byteArrayOf(
                0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
                0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
            )
            val realPng = File(sandbox, "diagram.png").apply { writeBytes(pngBytes) }
            val disguisedPng = File(sandbox, "disguised_png.txt").apply { writeBytes(pngBytes) }
            val pdfBytes = ("%PDF-1.7\n1 0 obj\n<< /Length 4 >>\nstream\n").toByteArray(Charsets.US_ASCII) +
                byteArrayOf(0x00, 0x01, 0x02, 0x00)
            val realPdf = File(sandbox, "spec.pdf").apply { writeBytes(pdfBytes) }
            val disguisedPdf = File(sandbox, "disguised_pdf.log").apply { writeBytes(pdfBytes) }
            val nulBinaryTxt = File(sandbox, "nul_binary.txt").apply {
                writeBytes("header".toByteArray(Charsets.UTF_8) + byteArrayOf(0x00, 0xFF.toByte(), 0xFE.toByte()))
            }

            assertNull(loadAttachmentPreviewText(null, realPng.absolutePath, "image/png"))
            assertNull(loadAttachmentPreviewText(null, disguisedPng.absolutePath, "text/plain"))
            assertNull(loadAttachmentPreviewText(null, realPdf.absolutePath, "application/pdf"))
            assertNull(loadAttachmentPreviewText(null, disguisedPdf.absolutePath, "text/plain"))
            assertNull(loadAttachmentPreviewText(null, nulBinaryTxt.absolutePath, "text/plain"))

            val missingFile = File(sandbox, "does_not_exist.kt")
            assertNull(loadAttachmentPreviewText(null, missingFile.absolutePath, "text/plain"))
            assertNull(loadAttachmentPreviewText(null, missingFile.toURI().toString(), "text/plain"))
            assertNull(loadAttachmentPreviewText(null, sandbox.absolutePath, "text/plain"))
            assertNull(loadAttachmentPreviewText(null, "   ", "text/plain"))
        } finally {
            sandbox.deleteRecursively()
        }
    }

    @Test
    fun inlinePreviewRequestRoutesLocalAttachmentsToInspectorAndKeepsHttpExternal() {
        val localImage = AndroidInlinePreviewRequest("file:///data/user/0/com.nola/files/chart.png", "image/png", "chart.png")
        val localCode = AndroidInlinePreviewRequest("file:///data/user/0/com.nola/files/main.kt", "text/x-kotlin", "main.kt")
        val contentDoc = AndroidInlinePreviewRequest("content://com.nola.documents/item/7", "text/plain", "notes.txt")
        val rawPath = AndroidInlinePreviewRequest("/data/user/0/com.nola/cache/trace.log", "text/plain", "trace.log")

        for (req in listOf(localImage, localCode, contentDoc, rawPath)) {
            assertTrue(canPreviewAttachmentUri(req.uri))
            assertFalse(isExternalAnswerSource(req.uri))
            assertEquals(AttachmentPreviewTarget.InlineInspector, resolveAttachmentPreviewTarget(req.uri, hasInlineInspector = true))
        }

        for (url in listOf("https://docs.example.com/architecture.pdf", "http://specs.example.org/v2")) {
            assertTrue(canPreviewAttachmentUri(url))
            assertTrue(isExternalAnswerSource(url))
            assertEquals(AttachmentPreviewTarget.ExternalBrowser, resolveAttachmentPreviewTarget(url, hasInlineInspector = true))
        }

        for (bad in listOf("", "   ", "javascript:alert(1)", "https://user:secret@example.com/doc", "ftp://files.example.com/a")) {
            assertEquals(AttachmentPreviewTarget.Unsupported, resolveAttachmentPreviewTarget(bad))
        }

        var activeInspector: ConversationInspector? = ConversationInspector.Resources
        var activePreview: AndroidInlinePreviewRequest? = localImage
        assertEquals(localImage, activePreview)
        activePreview = localCode
        assertNotEquals(localImage, activePreview)
        assertEquals("main.kt", activePreview.title)
        activePreview = null
        assertNull(activePreview)
        activeInspector = toggleInspector(activeInspector, ConversationInspector.Resources)
        assertNull(activeInspector)
        activeInspector = toggleInspector(activeInspector, ConversationInspector.Resources)
        assertEquals(ConversationInspector.Resources, activeInspector)
    }

    // -------------------------------------------------------------------------
    // 3. Non-Chat Modules: Intelligence, Models, Data Sources, Scheduled, Activity, Updates
    // -------------------------------------------------------------------------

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

    @Test
    fun deviceModelDownloadProgressThrottlesRapidChunksAndEmitsFinal100Percent() {
        val total = 1_000_000_000L
        assertTrue(
            DeviceModelStore.shouldEmitDownloadProgress(
                downloadedBytes = 8_192L,
                totalBytes = total,
                nowMs = 1_000L,
                lastEmittedTimeMs = Long.MIN_VALUE,
                lastEmittedFraction = -1f,
            )
        )
        assertFalse(
            DeviceModelStore.shouldEmitDownloadProgress(
                downloadedBytes = 16_384L,
                totalBytes = total,
                nowMs = 1_010L,
                lastEmittedTimeMs = 1_000L,
                lastEmittedFraction = 8_192f / total.toFloat(),
            )
        )
        assertTrue(
            DeviceModelStore.shouldEmitDownloadProgress(
                downloadedBytes = 16_384L,
                totalBytes = total,
                nowMs = 1_100L,
                lastEmittedTimeMs = 1_000L,
                lastEmittedFraction = 8_192f / total.toFloat(),
            )
        )
        assertTrue(
            DeviceModelStore.shouldEmitDownloadProgress(
                downloadedBytes = 6_000_000L,
                totalBytes = total,
                nowMs = 1_010L,
                lastEmittedTimeMs = 1_000L,
                lastEmittedFraction = 0f,
            )
        )
        assertTrue(
            DeviceModelStore.shouldEmitDownloadProgress(
                downloadedBytes = total,
                totalBytes = total,
                nowMs = 1_001L,
                lastEmittedTimeMs = 1_000L,
                lastEmittedFraction = 0.999f,
            )
        )
    }

    @Test
    fun directGgufUrlQueryMatchesOnlyHttpAndHttpsGgufUrls() {
        assertTrue(isDirectGgufUrlQuery("https://huggingface.co/org/repo/resolve/main/model.gguf"))
        assertTrue(isDirectGgufUrlQuery("http://localhost:8080/weights/Model-Q4.GGUF?download=1"))

        assertFalse(isDirectGgufUrlQuery("qwen2.5"))
        assertFalse(isDirectGgufUrlQuery("Qwen/Qwen2.5-7B-Instruct-GGUF"))
        assertFalse(isDirectGgufUrlQuery("https://huggingface.co/org/repo"))
        assertFalse(isDirectGgufUrlQuery("file:///sdcard/model.gguf"))
        assertFalse(isDirectGgufUrlQuery(""))
    }

    @Test
    fun modelScopeAndHuggingFaceParsersSelectPreferredGgufAndBuildSourceUrls() {
        val msFilesBody = """
            {
              "Code": 200,
              "Data": {
                "Files": [
                  {"Name": "README.md", "Path": "README.md", "Size": 1024},
                  {"Name": "qwen2.5-7b-q8_0.gguf", "Path": "qwen2.5-7b-q8_0.gguf", "Size": 8000000000},
                  {"Name": "qwen2.5-7b-Q4_K_M.gguf", "Path": "qwen2.5-7b-Q4_K_M.gguf", "Size": 4500000000}
                ]
              }
            }
        """.trimIndent()
        val parsedFiles = parseModelScopeRepoFilesResponse(msFilesBody)
        assertEquals(3, parsedFiles.size)

        val msSearchBody = """
            {
              "Code": 200,
              "Data": {
                "Model": {
                  "Models": [
                    {"Path": "Qwen", "Name": "Qwen2.5-7B-Instruct-GGUF"}
                  ]
                }
              }
            }
        """.trimIndent()
        val msEntries = parseModelScopeGgufSearchResponse(msSearchBody) { repoId ->
            assertEquals("Qwen/Qwen2.5-7B-Instruct-GGUF", repoId)
            parsedFiles
        }
        assertEquals(1, msEntries.size)
        val msEntry = msEntries.single()
        assertEquals("ms-qwen-qwen2.5-7b-instruct-gguf", msEntry.id)
        assertEquals("Qwen", msEntry.publisher)
        assertEquals("Qwen2.5-7B-Instruct-GGUF", msEntry.displayName)
        assertEquals(4500000000L, msEntry.byteSize)
        assertEquals(
            "https://modelscope.cn/models/Qwen/Qwen2.5-7B-Instruct-GGUF/resolve/master/qwen2.5-7b-Q4_K_M.gguf",
            msEntry.downloadUrl(LocalModelDownloadSource.ModelScope),
        )

        val hfSearchBody = """
            [
              {
                "id": "bartowski/Llama-3.2-3B-Instruct-GGUF",
                "siblings": [
                  {"rfilename": "Llama-3.2-3B-Instruct-Q4_K_M.gguf"}
                ]
              }
            ]
        """.trimIndent()
        val hfEntries = parseHuggingFaceGgufSearchResponse(hfSearchBody)
        assertEquals(1, hfEntries.size)
        assertEquals(
            "https://huggingface.co/bartowski/Llama-3.2-3B-Instruct-GGUF/resolve/main/Llama-3.2-3B-Instruct-Q4_K_M.gguf",
            hfEntries.single().downloadUrl(LocalModelDownloadSource.HuggingFace),
        )
    }

    @Test
    fun dataSourcesViewModelPreservesNewerMutationErrorAndUsesLocalizedFallback() = runWithMainTestDispatcher { testDispatcher ->
        val refreshGate = CompletableDeferred<Unit>()
        var loadCalls = 0
        val vm = DataSourcesViewModel(
            operations = DataSourcesUiOperations(
                load = { refreshSources, previous ->
                    loadCalls += 1
                    if (refreshSources && loadCalls == 1) {
                        refreshGate.await()
                    }
                    previous.copy(isRefreshing = false, operationError = null)
                },
                save = { throw IllegalStateException() },
                delete = {},
                setEnabled = { _, _ -> },
            ),
            ioDispatcher = testDispatcher,
            fallbackErrorMessage = { "Localized fallback error" },
        )

        testDispatcher.scheduler.runCurrent()
        assertTrue(vm.uiState.value.isRefreshing)

        val source = CustomDataSourceConfig(
            id = "src-1",
            name = "News",
            location = "https://example.com/feed.xml",
        )
        var savedSuccess: Boolean? = null
        vm.validateAndSave(source) { savedSuccess = it }
        testDispatcher.scheduler.runCurrent()

        assertEquals(false, savedSuccess)
        assertEquals("Localized fallback error", vm.uiState.value.operationError)

        refreshGate.complete(Unit)
        advanceUntilIdle()
        assertEquals("Localized fallback error", vm.uiState.value.operationError)
    }

    @Test
    fun scheduledActionsViewModelRollsBackAtomicallyOnSaveToggleAndDeleteFailures() = runWithMainTestDispatcher {
        val repo = InMemoryScheduledActionRepository()
        var failSchedule = false
        var failCancel = false
        val scheduledIds = mutableListOf<String>()
        val cancelledIds = mutableListOf<String>()

        val vm = ScheduledActionsViewModel(
            repo = repo,
            schedule = { action ->
                if (failSchedule) throw IllegalStateException("schedule boom")
                scheduledIds += action.id
            },
            cancel = { id ->
                if (failCancel) throw IllegalStateException("cancel boom")
                cancelledIds += id
            },
        )
        advanceUntilIdle()

        val newAction = sampleAction(id = "act-new", enabled = true)
        failSchedule = true
        vm.save(newAction)
        advanceUntilIdle()
        assertNull("New action must be rolled back from DB", repo.getById("act-new"))
        assertFalse(vm.uiState.value.savePersistedBeforeFailure)
        assertEquals("schedule boom", vm.uiState.value.saveErrorMessage)

        failSchedule = false
        vm.save(newAction)
        advanceUntilIdle()
        assertNotNull(repo.getById("act-new"))

        failCancel = true
        vm.toggle("act-new", enabled = false)
        advanceUntilIdle()
        assertEquals(true, repo.getById("act-new")?.enabled)
        assertEquals("cancel boom", vm.uiState.value.errorMessage)

        vm.delete("act-new")
        advanceUntilIdle()
        assertNotNull("Deleted action must be restored if cancel() throws", repo.getById("act-new"))

        failCancel = false
        repo.failDelete = true
        cancelledIds.clear()
        vm.delete("act-new")
        advanceUntilIdle()
        assertTrue("cancel() must not run when DB delete fails", cancelledIds.isEmpty())
        assertNotNull(repo.getById("act-new"))

        repo.failDelete = false
        vm.delete("act-new")
        advanceUntilIdle()
        assertNull(repo.getById("act-new"))
        assertEquals(listOf("act-new"), cancelledIds)
    }

    @Test
    fun scheduleFrequencyLabelResMatchesExplicitlyAndFlagsUnknownValues() {
        assertEquals(R.string.scheduled_once, scheduleFrequencyLabelRes("once"))
        assertEquals(R.string.scheduled_daily, scheduleFrequencyLabelRes("daily"))
        assertEquals(R.string.scheduled_weekly, scheduleFrequencyLabelRes("weekly"))

        assertEquals(R.string.scheduled_frequency_unsupported, scheduleFrequencyLabelRes("monthly"))
        assertEquals(R.string.scheduled_frequency_unsupported, scheduleFrequencyLabelRes("cron"))
        assertEquals(R.string.scheduled_frequency_unsupported, scheduleFrequencyLabelRes("none"))
        assertEquals(R.string.scheduled_frequency_unsupported, scheduleFrequencyLabelRes(""))
    }

    @Test
    fun parseSoftwareUpdateSnapshotRejectsIncompleteReleaseMetadata() {
        val missingVersion = JsonObject(
            mapOf(
                "status" to JsonPrimitive("available"),
                "release" to JsonObject(emptyMap()),
            )
        )
        try {
            parseSoftwareUpdateSnapshot(missingVersion)
            fail("Expected IOException for missing release version")
        } catch (expected: IOException) {
            assertTrue(expected.message.orEmpty().isNotBlank())
        }
    }

    @Test
    fun resolveActivityDisplayTitleProvidesLocalizedFallbackForBlankAndPlaceholderTitles() {
        val fallback = "Untitled"
        val convId = "123e4567-e89b-12d3-a456-426614174000"

        assertEquals(fallback, resolveActivityDisplayTitle("", convId, fallback))
        assertEquals(fallback, resolveActivityDisplayTitle("   \t\n  ", convId, fallback))
        assertEquals(fallback, resolveActivityDisplayTitle(null, convId, fallback))
        assertEquals(fallback, resolveActivityDisplayTitle("New conversation", convId, fallback))
        assertEquals(fallback, resolveActivityDisplayTitle("新对话", convId, fallback))
        assertEquals(fallback, resolveActivityDisplayTitle(convId, convId, fallback))
        assertEquals(fallback, resolveActivityDisplayTitle("Conversation 123e4567", convId, fallback))
        assertEquals(fallback, resolveActivityDisplayTitle("Session deadbeef", convId, fallback))

        assertEquals("Review scheduled permission", resolveActivityDisplayTitle("  Review scheduled permission  ", convId, fallback))
        assertEquals("请用一句简短的中文回复", resolveActivityDisplayTitle("请用一句简短的中文回复", convId, fallback))
    }

    @Test
    fun semanticToolStatusVisualKindMapsCanonicalAndHostToolStatesDeterministically() {
        assertEquals(ToolStatusVisualKind.Running, resolveToolStatusVisualKind(ConversationProjectionV1.ActivityState.Pending))
        assertEquals(ToolStatusVisualKind.Running, resolveToolStatusVisualKind(ConversationProjectionV1.ActivityState.Running))
        assertEquals(ToolStatusVisualKind.Completed, resolveToolStatusVisualKind(ConversationProjectionV1.ActivityState.Completed))
        assertEquals(ToolStatusVisualKind.Failed, resolveToolStatusVisualKind(ConversationProjectionV1.ActivityState.Failed))
        assertEquals(ToolStatusVisualKind.Waiting, resolveToolStatusVisualKind(ConversationProjectionV1.ActivityState.WaitingForPermission))
        assertEquals(ToolStatusVisualKind.Waiting, resolveToolStatusVisualKind(ConversationProjectionV1.ActivityState.WaitingForInput))
        assertEquals(ToolStatusVisualKind.Neutral, resolveToolStatusVisualKind(ConversationProjectionV1.ActivityState.Cancelled))
        assertEquals(ToolStatusVisualKind.Neutral, resolveToolStatusVisualKind(ConversationProjectionV1.ActivityState.Sealed))

        assertEquals(HostToolVisualKind.Running, resolveHostToolVisualKind("running", error = false))
        assertEquals(HostToolVisualKind.Running, resolveHostToolVisualKind(" RUNNING ", error = true))
        assertEquals(HostToolVisualKind.PermissionRequired, resolveHostToolVisualKind("permission_required", error = false))
        assertEquals(HostToolVisualKind.PermissionRequired, resolveHostToolVisualKind("permissionRequired", error = false))
        assertEquals(HostToolVisualKind.Failed, resolveHostToolVisualKind("failed", error = false))
        assertEquals(HostToolVisualKind.Failed, resolveHostToolVisualKind("error", error = false))
        assertEquals(HostToolVisualKind.Failed, resolveHostToolVisualKind("completed", error = true))
        assertEquals(HostToolVisualKind.Completed, resolveHostToolVisualKind("completed", error = false))
        assertEquals(HostToolVisualKind.Completed, resolveHostToolVisualKind("succeeded", error = false))
    }

    @Test
    fun todayPendingResponseReaderIgnoresUnknownKeysAndDecodesCorePayloadWithOptionalFields() {
        val rawCorePayload = buildJsonObject {
            put("date", "2026-11-27")
            put("sessions_today", buildJsonArray {
                add(buildJsonObject {
                    put("id", "conv-1")
                    put("title", "Morning standup")
                    put("updated_at", "2026-11-27T09:00:00Z")
                })
            })
            put("active_goals", buildJsonArray {})
            put("completed_goals_today", buildJsonArray {})
            put("facts", buildJsonArray { add(JsonPrimitive("1 conversation(s) active today")) })
            put("attention_items", buildJsonArray {
                add(buildJsonObject {
                    put("conversation_id", "conv-1")
                    put("title", "Morning standup")
                    put("reason", "waiting_for_user_input")
                })
            })
            put("conversations", buildJsonArray {
                add(buildJsonObject {
                    put("conversationId", "conv-1")
                    put("id", "conv-1")
                    put("title", "Morning standup")
                    put("isPinned", false)
                    put("revision", 3)
                    put("updated_at_ms", 1787443200000L)
                    put("executionBackend", "nola-v2")
                })
                add(buildJsonObject {
                    put("conversation_id", "conv-2")
                    put("title", "Needs approval")
                    put("revision", 5)
                    put("updated_at_ms", 1787443300000L)
                    put("needs_response", true)
                    put("active_run", buildJsonObject {
                        put("run_id", "run-2")
                        put("assistant_message_id", "asst-2")
                    })
                    put("open_waits", buildJsonArray { add(buildJsonObject { put("id", "wait-1") }) })
                })
            })
            put("recent_conversations", buildJsonArray {
                add(buildJsonObject {
                    put("conversationId", "conv-1")
                    put("title", "Morning standup")
                    put("revision", 3)
                    put("updated_at_ms", 1787443200000L)
                })
            })
            put("unrepresented_expert_contexts", buildJsonArray {})
            put("needs_attention", true)
            put("has_more_conversations", false)
            put("next_conversation_offset", JsonNull)
            put("queued_instances", buildJsonArray {})
            put("has_more_queued_instances", false)
        }

        val reader = TodayPendingResponseReader { query ->
            assertEquals(JsonPrimitive("load_today_facts"), query["type"])
            rawCorePayload
        }

        val snapshot = reader.read()
        assertTrue(snapshot.needsAttention)
        assertEquals(2, snapshot.conversations.size)
        assertEquals("conv-1", snapshot.conversations[0].conversationId)
        assertEquals("Morning standup", snapshot.conversations[0].title)
        assertFalse(snapshot.conversations[0].needsResponse)
        assertNull(snapshot.conversations[0].activeRun)
        assertTrue(snapshot.conversations[0].openWaits.isEmpty())
        assertTrue(snapshot.conversations[0].expertContexts.isEmpty())

        assertEquals("conv-2", snapshot.conversations[1].conversationId)
        assertTrue(snapshot.conversations[1].needsResponse)
        assertEquals("run-2", snapshot.conversations[1].activeRun?.runId)
        assertEquals(1, snapshot.conversations[1].openWaits.size)
        assertEquals(1, snapshot.recentConversations.size)
        assertNull(snapshot.nextConversationOffset)
    }

    // -------------------------------------------------------------------------
    // 4. Security, WebHost Wire Protocol & Loopback / Live / JNI E2E
    // -------------------------------------------------------------------------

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

        val lanTrustManager = PinnedCertificateTrustManager(expectedSha256 = validPin, allowSelfSignedPin = true)
        lanTrustManager.checkServerTrusted(arrayOf(validCert), "RSA")

        val wrongPinTrustManager = PinnedCertificateTrustManager(expectedSha256 = wrongPin, allowSelfSignedPin = true)
        try {
            wrongPinTrustManager.checkServerTrusted(arrayOf(validCert), "RSA")
            fail("Expected mismatched SHA-256 pin to throw CertificateException")
        } catch (_: CertificateException) {
        }

        try {
            lanTrustManager.checkServerTrusted(emptyArray(), "RSA")
            fail("Expected empty certificate chain to throw CertificateException")
        } catch (_: CertificateException) {
        }
        try {
            lanTrustManager.checkServerTrusted(null, "RSA")
            fail("Expected null certificate chain to throw CertificateException")
        } catch (_: CertificateException) {
        }

        val expiredCert = generateSelfSignedCertificate(expired = true)
        val expiredLanTrustManager = PinnedCertificateTrustManager(
            expectedSha256 = sha256Hex(expiredCert.encoded),
            allowSelfSignedPin = true,
        )
        try {
            expiredLanTrustManager.checkServerTrusted(arrayOf(expiredCert), "RSA")
            fail("Expected expired pinned certificate to throw CertificateException")
        } catch (_: CertificateException) {
        }

        val publicTrustManager = PinnedCertificateTrustManager(expectedSha256 = validPin, allowSelfSignedPin = false)
        try {
            publicTrustManager.checkServerTrusted(arrayOf(validCert), "RSA")
            fail("Expected self-signed certificate on public host to fail CA verification")
        } catch (_: CertificateException) {
        }
    }

    @Test
    fun streamBoundAgentRequestPreservesMultimodalAttachmentsModelIntentProfileIdAndSubmissionMetadata() = runBlocking {
        val token = "bound-agent-stream-token"
        val messages = ModelInput(
            messages = listOf(mapOf("role" to "user", "content" to "Describe this diagram")),
            attachments = listOf(ModelAttachment(name = "diagram.png", mimeType = "image/png", base64Data = "iVBORw0KGgo=")),
        ).providerMessages()

        val identity = RemoteSubmissionIdentity(
            sourceHostId = "host-alpha",
            clientId = "android-client-1",
            conversationId = "conv-mm-1",
            submissionId = "sub-mm-1",
            userMessageId = "ui:sub-mm-1:user",
            assistantMessageId = "sub-mm-1:assistant",
        )
        val baseBody = buildWebHostAgentRequestBody(
            messages = messages,
            conversationId = identity.conversationId,
            allowLocalDevTools = false,
            maxIterations = 12,
            timezone = "Asia/Shanghai",
            language = "zh-CN",
            agentMode = true,
            permissionProfile = AndroidAgentPermissionMode.AllowAll,
            responseStyle = "concise",
            customSystemPrompt = "Be precise.",
            nativeAppHostId = "desktop-1",
            expectedHostId = identity.sourceHostId,
            clientId = identity.clientId,
            executionBackend = "nola",
            externalSessionId = "",
            submissionId = identity.submissionId,
            queuedUserCommandId = identity.submissionId,
        )
        val toolPlanRef = buildJsonObject {
            put("plan_id", "plan-42")
            put("digest", "b".repeat(64))
        }
        val modelIntent = buildJsonObject {
            put("profile_id", "profile-claude-4")
            put("expected_revision", 7)
            put("tier", "balanced")
            put("overrides", buildJsonObject {})
        }
        val frozenRequest = JsonObject(
            MobileCrypto.payloadJsonObject(baseBody) + mapOf(
                "model_intent" to modelIntent,
                "tool_plan_ref" to toolPlanRef,
                "external_session_id" to JsonPrimitive("ext-sess-9"),
            ),
        )
        val submission = FrozenRemoteSubmission(
            identity = identity,
            requestDigest = "a".repeat(64),
            request = prepareBoundAgentStreamPayload(frozenRequest),
        )

        val built = submission.wireRequest()
        assertEquals(JsonPrimitive("Describe this diagram"), built["content"])
        assertEquals(JsonPrimitive("profile-claude-4"), built["modelId"])
        assertEquals(modelIntent, built["model_intent"])
        assertEquals(JsonPrimitive(identity.submissionId), built["submission_id"])
        assertEquals(JsonPrimitive(identity.userMessageId), built["user_message_id"])
        assertEquals(JsonPrimitive(identity.assistantMessageId), built["assistant_message_id"])
        assertEquals(JsonPrimitive(identity.submissionId), built["queued_user_command_id"])
        assertEquals(toolPlanRef, built["tool_plan_ref"])
        assertEquals(JsonPrimitive("Be precise."), built["custom_system_prompt"])
        assertEquals(JsonPrimitive("concise"), built["response_style"])
        assertEquals(JsonPrimitive(identity.sourceHostId), built["expected_host_id"])
        assertEquals(JsonPrimitive(identity.clientId), built["client_id"])
        assertEquals(JsonPrimitive("nola"), built["execution_backend"])
        assertEquals(JsonPrimitive("ext-sess-9"), built["external_session_id"])

        val builtMessages = built["messages"] as JsonArray
        assertEquals(1, builtMessages.size)
        val builtAttachments = built["attachments"] as JsonArray
        assertEquals(1, builtAttachments.size)
        assertEquals(JsonPrimitive("data:image/png;base64,iVBORw0KGgo="), builtAttachments[0].jsonObject["dataUrl"])
        assertEquals(JsonPrimitive("image/png"), builtAttachments[0].jsonObject["mimeType"])

        val capturedLine = AtomicReference("")
        val capturedDecoded = AtomicReference<JsonObject?>(null)
        val executor = Executors.newSingleThreadExecutor()
        val server = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        executor.submit {
            server.accept().use { socket ->
                val (line, _, rawBody) = readHttpRequest(socket)
                capturedLine.set(line)
                capturedDecoded.set(
                    MobileCrypto.decryptJsonObject(json.decodeFromString<EncryptedEnvelope>(rawBody), token),
                )
                val delta = MobileCrypto.encryptJsonObject(
                    buildJsonObject {
                        put("type", "text_delta")
                        put("delta", "Image analyzed")
                    },
                    token,
                ).copy(type = "encrypted")
                writeHttpResponse(socket, "text/event-stream", "data: ${json.encodeToString(delta)}\n\ndata: [DONE]\n\n")
            }
        }

        val client = HttpClient(CIO)
        try {
            val service = WebHostApiServiceImpl(client, SseClient(client), WebHostHttpClientFactory(client))
            val events = service.streamBoundAgentRequest(
                hostBaseUrl = "http://127.0.0.1:${server.localPort}",
                token = token,
                submission = submission,
            ).toList()

            assertTrue(capturedLine.get().startsWith("POST /api/mobile/chat/conversations/conv-mm-1/messages "))
            assertEquals(listOf(SseEvent.V2TextDelta("Image analyzed")), events)
            val wire = requireNotNull(capturedDecoded.get())
            assertEquals(submission.wireRequest(), wire)
            assertEquals(JsonPrimitive("Describe this diagram"), wire["content"])
            assertEquals(JsonPrimitive("profile-claude-4"), wire["modelId"])
            assertEquals(modelIntent, wire["model_intent"])
            assertEquals(toolPlanRef, wire["tool_plan_ref"])
            assertEquals(JsonPrimitive("Be precise."), wire["custom_system_prompt"])
            assertEquals(JsonPrimitive("concise"), wire["response_style"])
            assertEquals(JsonPrimitive("ext-sess-9"), wire["external_session_id"])
            assertEquals(1, wire["attachments"]?.jsonArray?.size)
            assertEquals(1, wire["messages"]?.jsonArray?.size)
        } finally {
            client.close()
            server.close()
            executor.shutdownNow()
        }
    }

    @Test
    fun resumeRemoteConversationObservesViaGetInsteadOfPostingEmptyPromptToMessages() = runBlocking {
        val token = "resume-observe-token"
        val recordedRequests = CopyOnWriteArrayList<Triple<String, Map<String, String>, String>>()
        val executor = Executors.newSingleThreadExecutor()
        val server = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        executor.submit {
            server.accept().use { socket ->
                recordedRequests.add(readHttpRequest(socket))
                val encryptedObs = json.encodeToString(
                    MobileCrypto.encryptJsonObject(
                        buildJsonObject {
                            put("source_host_id", "host-1")
                            put("conversation_id", "conv-live")
                            put("client_id", "client-1")
                            put("result", buildJsonObject { put("status", "running") })
                        },
                        token,
                    ).copy(type = "encrypted"),
                )
                writeHttpResponse(socket, "application/json", encryptedObs)
            }
            server.accept().use { socket ->
                recordedRequests.add(readHttpRequest(socket))
                val delta = MobileCrypto.encryptJsonObject(
                    buildJsonObject {
                        put("type", "text_delta")
                        put("delta", "resumed chunk")
                    },
                    token,
                ).copy(type = "encrypted")
                writeHttpResponse(socket, "text/event-stream", "data: ${json.encodeToString(delta)}\n\ndata: [DONE]\n\n")
            }
        }

        val client = HttpClient(CIO)
        try {
            val baseUrl = "http://127.0.0.1:${server.localPort}"
            val service = WebHostApiServiceImpl(client, SseClient(client), WebHostHttpClientFactory(client))
            val request = remoteResumeRequest(
                hostId = "host-1",
                clientId = "client-1",
                key = RemoteRunKey("conv-live", "run-77", "asst-77"),
            )

            val jsonModeEvents = service.resumeRemoteConversation(baseUrl, token, request).toList()
            val sseModeEvents = service.resumeRemoteConversation(baseUrl, token, request).toList()

            assertTrue(jsonModeEvents.isEmpty())
            assertEquals(listOf(SseEvent.V2TextDelta("resumed chunk")), sseModeEvents)
            assertEquals(2, recordedRequests.size)
            for ((line, headers, body) in recordedRequests) {
                assertTrue("Expected GET /observe, got: $line", line.startsWith("GET /api/mobile/chat/conversations/conv-live/observe?"))
                assertFalse("Must never POST to /messages", line.contains("/messages"))
                assertTrue(line.contains("expected_host_id=host-1"))
                assertTrue(line.contains("client_id=client-1"))
                assertTrue(line.contains("expected_run_id=run-77"))
                assertEquals("", body)
                assertEquals("aes-gcm-v1", headers["x-nola-mobile-crypto"])
                assertNotNull(headers["x-nola-mobile-auth"])
            }
        } finally {
            client.close()
            server.close()
            executor.shutdownNow()
        }
    }

    @Test
    fun expertMessageCommandPreservesOperationAndRequestKeys() = runBlocking {
        val token = "expert-op-token"
        val capturedBodies = CopyOnWriteArrayList<JsonObject>()
        val capturedLines = CopyOnWriteArrayList<String>()
        val executor = Executors.newSingleThreadExecutor()
        val server = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        val operations = listOf("parent", "admit", "manifest")
        executor.submit {
            repeat(operations.size) {
                server.accept().use { socket ->
                    val (line, _, rawBody) = readHttpRequest(socket)
                    capturedLines.add(line)
                    capturedBodies.add(
                        MobileCrypto.decryptJsonObject(json.decodeFromString<EncryptedEnvelope>(rawBody), token),
                    )
                    val reply = json.encodeToString(
                        MobileCrypto.encryptJsonObject(
                            buildJsonObject {
                                put("ok", true)
                                put("host_id", "host-1")
                                put("client_id", "client-1")
                            },
                            token,
                        ).copy(type = "encrypted"),
                    )
                    writeHttpResponse(socket, "application/json", reply)
                }
            }
        }

        val client = HttpClient(CIO)
        try {
            val baseUrl = "http://127.0.0.1:${server.localPort}"
            val service = WebHostApiServiceImpl(client, SseClient(client), WebHostHttpClientFactory(client))
            for (op in operations) {
                service.expertMessageCommand(
                    hostBaseUrl = baseUrl,
                    token = token,
                    operation = op,
                    request = buildJsonObject {
                        put("expected_host_id", "host-1")
                        put("client_id", "client-1")
                        put("conversation_id", "conv-room-1")
                    },
                )
            }

            assertEquals(operations.size, capturedBodies.size)
            for (i in operations.indices) {
                assertTrue(capturedLines[i].startsWith("POST /api/mobile/agent-rooms "))
                assertEquals(JsonPrimitive(operations[i]), capturedBodies[i]["operation"])
                assertEquals(JsonPrimitive(operations[i]), capturedBodies[i]["type"])
                assertEquals(JsonPrimitive("host-1"), capturedBodies[i]["expected_host_id"])
                assertEquals(JsonPrimitive("client-1"), capturedBodies[i]["client_id"])
                assertEquals(JsonPrimitive("conv-room-1"), capturedBodies[i]["conversation_id"])
            }
        } finally {
            client.close()
            server.close()
            executor.shutdownNow()
        }
    }

    @Test
    fun liveNolaWebServerExercisesWebHostApiServiceEndToEnd() = runBlocking {
        val repoRoot = locateRepoRoot()
        val nolaBin = File(repoRoot, "target/debug/nola")
        val webRoot = File(repoRoot, "apps/web")
        assertTrue("Expected compiled nola binary at ${nolaBin.absolutePath}", nolaBin.isFile)
        assertTrue("Expected web root at ${webRoot.absolutePath}", webRoot.isDirectory)

        val tempRoot = createPrivateTempDir("nola-android-live-web-e2e-")
        val homeDir = File(tempRoot, "home").apply { mkdirs() }
        val workDir = File(tempRoot, "workspace").apply { mkdirs() }
        val dbFile = File(tempRoot, "nola.db")
        val liveToken = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90"

        val capturedUpstreamBody = AtomicReference<JsonObject?>(null)
        val upstreamExecutor = Executors.newSingleThreadExecutor()
        val upstreamServer = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        upstreamExecutor.submit {
            while (!upstreamServer.isClosed) {
                val socket = runCatching { upstreamServer.accept() }.getOrNull() ?: break
                socket.use { sock ->
                    val (reqLine, _, rawBody) = readHttpRequest(sock)
                    if (reqLine.startsWith("POST ") && reqLine.contains("/chat/completions")) {
                        val parsed = runCatching { json.parseToJsonElement(rawBody).jsonObject }.getOrNull()
                        capturedUpstreamBody.set(parsed)
                        val sseBody = buildString {
                            append(
                                """data: {"id":"chatcmpl-live-e2e","object":"chat.completion.chunk","created":1787443200,"model":"profile-live-vision","choices":[{"index":0,"delta":{"role":"assistant","content":"Live diagram analyzed OK"},"finish_reason":null}]}""",
                            )
                            append("\n\n")
                            append(
                                """data: {"id":"chatcmpl-live-e2e","object":"chat.completion.chunk","created":1787443200,"model":"profile-live-vision","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":12,"completion_tokens":4,"total_tokens":16}}""",
                            )
                            append("\n\n")
                            append("data: [DONE]\n\n")
                        }
                        writeHttpResponse(sock, "text/event-stream", sseBody)
                    } else {
                        writeHttpResponse(sock, "application/json", """{"data":[{"id":"profile-live-vision"}]}""")
                    }
                }
            }
        }

        val configFile = File(tempRoot, "nola-config.json")
        configFile.writeText(
            """
            {
              "llm": {
                "default_model": {
                  "connection": "mock_upstream",
                  "model": "default-fallback-model"
                },
                "connections": [
                  {
                    "id": "mock_upstream",
                    "endpoint": "http://127.0.0.1:${upstreamServer.localPort}/v1",
                    "protocol": "chat_completions",
                    "api_key": "mock-upstream-key",
                    "models": [
                      { "id": "default-fallback-model" },
                      {
                        "id": "profile-live-vision",
                        "capabilities": { "image_input": true }
                      }
                    ]
                  }
                ]
              },
              "network_policy": "allow",
              "max_iterations": 4
            }
            """.trimIndent(),
        )

        var webProc: Process? = null
        val client = HttpClient(CIO)
        try {
            runNolaCli(
                nolaBin = nolaBin,
                homeDir = homeDir,
                workDir = workDir,
                args = listOf("--db", dbFile.absolutePath, "--project", workDir.absolutePath, "config", "apply", configFile.absolutePath),
            )

            val webPort = findFreeLoopbackPort()
            val baseUrl = "http://127.0.0.1:$webPort"
            val webLog = File(tempRoot, "nola-web.log")
            val pb = ProcessBuilder(
                nolaBin.absolutePath,
                "--db",
                dbFile.absolutePath,
                "--project",
                workDir.absolutePath,
                "web",
                "--host",
                "127.0.0.1",
                "--port",
                webPort.toString(),
                "--web-root",
                webRoot.absolutePath,
            )
            pb.directory(workDir)
            pb.redirectErrorStream(true)
            pb.redirectOutput(webLog)
            pb.environment().apply {
                put("HOME", homeDir.absolutePath)
                put("NOLA_WEB_ACCESS_TOKEN", liveToken)
                put("NO_PROXY", "127.0.0.1,localhost")
                put("no_proxy", "127.0.0.1,localhost")
            }
            webProc = pb.start()

            val health = waitForLiveHealth(client, baseUrl, webProc, webLog)
            assertEquals(JsonPrimitive(true), health["ok"])
            assertEquals(JsonPrimitive("2.0.0"), health["version"])
            assertEquals(JsonPrimitive("nola-v2"), health["service"])
            val hostId = requireNotNull(health["host"]?.jsonObject?.get("id")?.jsonPrimitive?.contentOrNull)
            assertTrue(hostId.isNotBlank())

            val sessionResp = client.get("$baseUrl/api/web/session")
            assertEquals(200, sessionResp.status.value)

            val service = WebHostApiServiceImpl(client, SseClient(client), WebHostHttpClientFactory(client))
            val settings = service.getAgentSettings(baseUrl, liveToken)
            assertEquals(VerifiedHostTransport.DirectWithoutTailcat, settings.verifiedTransport)

            val conversationId = service.v2CreateConversation(baseUrl, liveToken, "Live WebHost Multimodal E2E")
            assertTrue(conversationId.isNotBlank())

            val clientId = "android-live-e2e-client"
            val identity = RemoteSubmissionIdentity(
                sourceHostId = hostId,
                clientId = clientId,
                conversationId = conversationId,
                submissionId = "sub-live-mm-1",
                userMessageId = "sub-live-mm-1",
                assistantMessageId = "sub-live-mm-1:assistant",
            )
            val messages = ModelInput(
                messages = listOf(mapOf("role" to "user", "content" to "Describe this diagram")),
                attachments = listOf(
                    ModelAttachment(name = "diagram.png", mimeType = "image/png", base64Data = "iVBORw0KGgo="),
                ),
            ).providerMessages()
            val baseBody = buildWebHostAgentRequestBody(
                messages = messages,
                conversationId = conversationId,
                allowLocalDevTools = false,
                maxIterations = 4,
                timezone = "UTC",
                language = "en-US",
                agentMode = true,
                permissionProfile = AndroidAgentPermissionMode.AllowAll,
                responseStyle = "concise",
                customSystemPrompt = "",
                nativeAppHostId = "",
                expectedHostId = hostId,
                clientId = clientId,
                executionBackend = "nola",
                externalSessionId = "",
                submissionId = identity.submissionId,
            )
            val modelIntent = buildJsonObject {
                put("profile_id", "profile-live-vision")
                put("expected_revision", 1)
                put("tier", "balanced")
                put("overrides", buildJsonObject {})
            }
            val frozenSubmission = preparePairedSubmission(
                JsonObject(MobileCrypto.payloadJsonObject(baseBody) + ("model_intent" to modelIntent)),
            ) { service.remoteSubmission(baseUrl, liveToken, it) }

            val altered = frozenSubmission.copy(request = JsonObject(frozenSubmission.request + ("unexpected_field" to JsonPrimitive(true))))
            val rejection = runCatching { service.streamBoundAgentRequest(baseUrl, liveToken, altered).toList() }.exceptionOrNull()
            assertNotNull("Changing one field after binding must fail before an upstream request", rejection)
            assertNull(capturedUpstreamBody.get())

            val streamEvents = service.streamBoundAgentRequest(baseUrl, liveToken, frozenSubmission).toList()
            val admitted = (streamEvents.first() as SseEvent.SubmissionReceipt).receipt
            assertEquals(identity.wire(), admitted["identity"])
            assertEquals(JsonPrimitive(frozenSubmission.requestDigest), admitted["request_digest"])
            val streamedText = streamEvents.filterIsInstance<SseEvent.V2TextDelta>().joinToString("") { it.delta }
            assertTrue("Expected live encrypted SSE reply from mock upstream, got events=$streamEvents", streamedText.contains("Live diagram analyzed OK"))

            val upstreamReq = requireNotNull(capturedUpstreamBody.get())
            assertEquals(JsonPrimitive("profile-live-vision"), upstreamReq["model"])
            val upstreamJsonStr = upstreamReq.toString()
            assertTrue(upstreamJsonStr.contains("Describe this diagram"))
            assertTrue(upstreamJsonStr.contains("data:image/png;base64,iVBORw0KGgo="))

            val resumeReq = remoteResumeRequest(
                hostId = hostId,
                clientId = clientId,
                key = RemoteRunKey(conversationId, identity.submissionId, identity.assistantMessageId),
            )
            assertTrue(service.resumeRemoteConversation(baseUrl, liveToken, resumeReq).toList().isEmpty())

            val observed = service.observeRemoteConversation(baseUrl, liveToken, resumeReq)
            assertEquals(JsonPrimitive(hostId), observed["source_host_id"])
            assertEquals(JsonPrimitive(conversationId), observed["conversation_id"])
            assertEquals(JsonPrimitive(clientId), observed["client_id"])
            val exactRun = decodeRemoteRunObservation(
                observed,
                hostId,
                clientId,
                conversationId,
                RemoteRunKey(conversationId, identity.submissionId, identity.assistantMessageId),
            )
            assertEquals(RemoteRunRecovery.Terminal, exactRun?.recovery)
            assertEquals(admitted, exactRun?.submissionReceipt)

            val localId = "android-list-entry"
            val history = requireNotNull(service.v2ChatHistory(baseUrl, liveToken, localId, conversationId, hostId, "", true))
            assertFalse(history.active)
            assertTrue(history.messages.any { it.role == ChatRole.user && "Describe this diagram" in it.text })
            assertTrue(history.messages.all { it.conversationId == localId })
            assertNull(service.v2ChatHistory(baseUrl, liveToken, localId, "absent-host-session", hostId, "", true))

            val messagesCheck = runNolaCli(
                nolaBin = nolaBin,
                homeDir = homeDir,
                workDir = workDir,
                args = listOf("--db", dbFile.absolutePath, "--project", workDir.absolutePath, "sessions", "show", conversationId, "--json"),
            )
            assertTrue(messagesCheck.contains("Describe this diagram"))

            for (op in listOf("parent", "admit", "manifest")) {
                val resp = service.expertMessageCommand(
                    hostBaseUrl = baseUrl,
                    token = liveToken,
                    operation = op,
                    request = buildJsonObject {
                        put("expected_host_id", hostId)
                        put("client_id", clientId)
                        put("conversation_id", conversationId)
                    },
                )
                assertEquals(JsonPrimitive(true), resp["ok"])
                assertEquals(JsonPrimitive(hostId), resp["host_id"])
                assertEquals(JsonPrimitive(clientId), resp["client_id"])
                assertEquals(JsonPrimitive(op), resp["result"]?.jsonObject?.get("operation"))
            }

            val errFailure = runCatching {
                service.agentRoomCommand(
                    hostBaseUrl = baseUrl,
                    token = liveToken,
                    request = buildJsonObject {
                        put("type", "nonexistent_room_op_check")
                        put("expected_host_id", hostId)
                    },
                )
            }.exceptionOrNull()
            val errMsg = errFailure?.message.orEmpty()
            assertNotNull("Expected 400 response for nonexistent agent_room op", errFailure)
            assertFalse("Error body must be decrypted, not raw ciphertext: $errMsg", errMsg.contains("\"ciphertext\""))
            assertTrue("Expected decrypted unsupported_command message, got: $errMsg", errMsg.contains("nonexistent_room_op_check"))

            val roomDir = service.agentRoomCommand(
                hostBaseUrl = baseUrl,
                token = liveToken,
                request = buildJsonObject {
                    put("type", "directory")
                    put("expected_host_id", hostId)
                },
            )
            assertEquals(JsonPrimitive(true), roomDir["ok"])
            assertEquals(JsonPrimitive(hostId), roomDir["host_id"])
        } finally {
            client.close()
            webProc?.let { p ->
                p.destroy()
                if (!p.waitFor(5, TimeUnit.SECONDS)) p.destroyForcibly()
            }
            upstreamServer.close()
            upstreamExecutor.shutdownNow()
            tempRoot.deleteRecursively()
        }
    }

    @Test
    fun realJniNolaCoreDecodesTodayFactsListActivityAndConfigOnlyModelConnections() {
        ensureJniLoaded()
        val repoRoot = locateRepoRoot()
        val nolaBin = File(repoRoot, "target/debug/nola")
        assertTrue("Expected compiled nola binary at ${nolaBin.absolutePath}", nolaBin.isFile)

        val tempRoot = createPrivateTempDir("nola-android-jni-e2e-")
        val homeDir = File(tempRoot, "home").apply { mkdirs() }
        val workDir = File(tempRoot, "workspace").apply { mkdirs() }
        val dbFile = File(tempRoot, "nola-jni.db")

        val configFile = File(tempRoot, "cfg-only.json")
        configFile.writeText(
            """
            {
              "llm": {
                "default_model": {
                  "connection": "cfg-only-jni",
                  "model": "gpt-5-jni"
                },
                "connections": [
                  {
                    "id": "cfg-only-jni",
                    "endpoint": "https://cfg-only.example.invalid/v1",
                    "protocol": "responses",
                    "models": [
                      { "id": "gpt-5-jni" }
                    ]
                  }
                ]
              }
            }
            """.trimIndent(),
        )
        runNolaCli(
            nolaBin = nolaBin,
            homeDir = homeDir,
            workDir = workDir,
            args = listOf("--db", dbFile.absolutePath, "--project", workDir.absolutePath, "config", "apply", configFile.absolutePath),
        )

        val runtime = openJvmAndroidApplicationRuntime(dbFile)
        try {
            runtime.v2CreateSession(title = "Waiting Sync", id = "conv-jni-wait")
            runtime.v2CreateSession(title = "Completed Sync", id = "conv-jni-done")
            val nowMs = System.currentTimeMillis()
            runtime.v2UpsertModuleRecord(
                kind = "automation_run",
                record = buildJsonObject {
                    put("id", "auto-jni-1")
                    put("automation_id", "auto-daily")
                    put("title", "Morning Brief")
                    put("summary", "Generated digest")
                    put("status", "completed")
                    put("scheduled_for_ms", nowMs)
                    put("updated_at_ms", nowMs)
                },
            )
            seedKvRow(dbFile, "open_waits:conv-jni-wait", """[{"wait_id":"wait-jni-1"}]""", nowMs)

            val snapshot = TodayPendingResponseReader(runtime).read()
            assertTrue(snapshot.needsAttention)
            val waitFact = requireNotNull(snapshot.conversations.firstOrNull { it.conversationId == "conv-jni-wait" })
            val doneFact = requireNotNull(snapshot.conversations.firstOrNull { it.conversationId == "conv-jni-done" })
            assertEquals("Waiting Sync", waitFact.title)
            assertTrue(waitFact.needsResponse)
            assertEquals(1, waitFact.openWaits.size)
            assertEquals("Completed Sync", doneFact.title)
            assertFalse(doneFact.needsResponse)
            assertTrue(doneFact.openWaits.isEmpty())

            val allEntries = runtime.executeQuery(
                buildJsonObject {
                    put("type", "list_activity")
                    put("needs_response", false)
                },
            ).jsonObject.getValue("entries").jsonArray.map { it.jsonObject }
            assertEquals(2, allEntries.size)
            assertTrue(allEntries.any { it["id"] == JsonPrimitive("conv-jni-wait") && it["needs_response"]?.jsonPrimitive?.boolean == true && it["section"] == JsonPrimitive("attention") })
            assertTrue(allEntries.none { it["id"] == JsonPrimitive("conv-jni-done") })
            assertTrue(allEntries.any { it["id"] == JsonPrimitive("auto-jni-1") && it["source"] == JsonPrimitive("automation") && it["section"] == JsonPrimitive("outcome") })

            val convExplicit = runtime.executeQuery(
                buildJsonObject {
                    put("type", "list_activity")
                    put("source", "conversation")
                    put("needs_response", false)
                },
            ).jsonObject.getValue("entries").jsonArray.map { it.jsonObject }
            assertTrue(convExplicit.any { it["id"] == JsonPrimitive("conv-jni-done") && it["needs_response"]?.jsonPrimitive?.boolean == false })

            val waitingOnly = runtime.executeQuery(
                buildJsonObject {
                    put("type", "list_activity")
                    put("needs_response", true)
                },
            ).jsonObject.getValue("entries").jsonArray.map { it.jsonObject }
            assertEquals(1, waitingOnly.size)
            assertEquals(JsonPrimitive("conv-jni-wait"), waitingOnly[0]["id"])

            val inventory = ModelConnectionRepository(runtime).load()
            val cfgConn = requireNotNull(inventory.connections.firstOrNull { it.id == "cfg-only-jni" })
            assertEquals("https://cfg-only.example.invalid/v1", cfgConn.address)
            assertTrue(cfgConn.enabled)
            assertTrue(cfgConn.models.contains("gpt-5-jni"))
        } finally {
            runtime.close()
            tempRoot.deleteRecursively()
        }
    }

    @Test
    fun localLoopbackMultiTurnSseDrivesReasoningToolsCautiousPermissionErrorAndColdReopen() = runBlocking {
        ensureJniLoaded()
        val sandbox = createPrivateTempDir("nola-android-loopback-multiturn-")
        val dbFile = File(sandbox, "multiturn-v2.db")
        val token = "loopback-multiturn-secret-token-2026"
        val convId = "conv-loopback-e2e-1"

        val openAiCallCount = AtomicInteger(0)
        val openAiCapturedBodies = CopyOnWriteArrayList<JsonObject>()
        val hostCapturedRequests = CopyOnWriteArrayList<Pair<String, JsonObject?>>()
        val executor = Executors.newCachedThreadPool()

        val openAiServer = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        val openAiLoop = executor.submit {
            while (!openAiServer.isClosed) {
                val socket = runCatching { openAiServer.accept() }.getOrNull() ?: break
                socket.use { sock ->
                    val (_, _, rawBody) = readHttpRequest(sock)
                    runCatching { json.parseToJsonElement(rawBody).jsonObject }.getOrNull()?.let { openAiCapturedBodies.add(it) }
                    when (openAiCallCount.incrementAndGet()) {
                        1 -> {
                            val sse = buildString {
                                append("data: ").append(
                                    """{"id":"cmpl-1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"第一步：读取目标文件并执行构建检查。"},"finish_reason":null}]}"""
                                ).append("\n\n")
                                append("data: ").append(
                                    """{"id":"cmpl-1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"reasoning_content":"第二步：并行发起 read_file 和 shell_exec 工具调用。"},"finish_reason":null}]}"""
                                ).append("\n\n")
                                append("data: ").append(
                                    """{"id":"cmpl-1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_read_1","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"README.md\"}"}}]},"finish_reason":null}]}"""
                                ).append("\n\n")
                                append("data: ").append(
                                    """{"id":"cmpl-1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"tool_calls":[{"index":1,"id":"call_shell_2","type":"function","function":{"name":"shell_exec","arguments":"{\"cmd\":\"cargo check --broken\"}"}}]},"finish_reason":"tool_calls"}]}"""
                                ).append("\n\n")
                                append("data: [DONE]\n\n")
                            }
                            writeHttpResponse(sock, "text/event-stream", sse)
                        }
                        2 -> {
                            val sse = buildString {
                                append("data: ").append(
                                    """{"id":"cmpl-2","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"role":"assistant","content":"### 工具执行汇总\n\n- `read_file` 成功读取文档。\n- `shell_exec` 返回非零退出码（exit code 1），已捕获 stderr。\n\n公式：${'$'}S_A = \\lambda \\cdot S_B + (\\text{一小坨残差})${'$'}" },"finish_reason":"stop"}],"usage":{"prompt_tokens":128,"completion_tokens":44,"total_tokens":172}}"""
                                ).append("\n\n")
                                append("data: [DONE]\n\n")
                            }
                            writeHttpResponse(sock, "text/event-stream", sse)
                        }
                        else -> {
                            val errJson = """{"error":{"type":"invalid_request_error","code":"context_length_exceeded","message":"Prompt exceeds context limit of 32768 tokens"}}"""
                            writeHttpResponse(sock, "application/json", errJson, statusCode = 400, reason = "Bad Request")
                        }
                    }
                }
            }
        }

        val hostMessageTurn = AtomicInteger(0)
        val hostServer = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        val hostLoop = executor.submit {
            while (!hostServer.isClosed) {
                val socket = runCatching { hostServer.accept() }.getOrNull() ?: break
                socket.use { sock ->
                    val (reqLine, _, rawBody) = readHttpRequest(sock)
                    val decodedBody = rawBody.takeIf { it.isNotBlank() }?.let {
                        MobileCrypto.decryptJsonObject(json.decodeFromString<EncryptedEnvelope>(it), token)
                    }
                    hostCapturedRequests.add(reqLine to decodedBody)

                    fun encFrame(obj: JsonObject): String {
                        val env = MobileCrypto.encryptJsonObject(obj, token).copy(type = "encrypted")
                        return "data: ${json.encodeToString(env)}\n\n"
                    }

                    when {
                        reqLine.contains("/permission ") -> {
                            val allow = decodedBody?.get("allow")?.jsonPrimitive?.boolean ?: false
                            val requestId = decodedBody?.get("request_id")?.jsonPrimitive?.content.orEmpty()
                            val reply = buildJsonObject {
                                put("ok", true)
                                put("request_id", requestId)
                                put("decision", if (allow) "approved" else "denied")
                                put("persisted", true)
                            }
                            val enc = json.encodeToString(MobileCrypto.encryptJsonObject(reply, token).copy(type = "encrypted"))
                            writeHttpResponse(sock, "application/json", enc)
                        }
                        reqLine.contains("/messages ") -> {
                            when (hostMessageTurn.incrementAndGet()) {
                                1 -> {
                                    val sse = buildString {
                                        append(encFrame(buildJsonObject {
                                            put("type", "session_started"); put("session_id", convId); put("model", "mock-qwen3")
                                        }))
                                        append(encFrame(buildJsonObject {
                                            put("type", "reasoning_delta"); put("delta", "分析任务并调用两个本地工具。")
                                        }))
                                        append(encFrame(buildJsonObject {
                                            put("type", "tool_started"); put("call_id", "call_read_1"); put("name", "read_file")
                                        }))
                                        append(encFrame(buildJsonObject {
                                            put("type", "tool_finished"); put("call_id", "call_read_1"); put("name", "read_file")
                                            put("is_error", false); put("summary", "Read 18 lines from README.md")
                                        }))
                                        append(encFrame(buildJsonObject {
                                            put("type", "tool_started"); put("call_id", "call_shell_2"); put("name", "shell_exec")
                                        }))
                                        append(encFrame(buildJsonObject {
                                            put("type", "tool_finished"); put("call_id", "call_shell_2"); put("name", "shell_exec")
                                            put("is_error", true); put("summary", "exit code 1: stderr: error[E0425]: cannot find value")
                                        }))
                                        append(encFrame(buildJsonObject {
                                            put("type", "text_delta"); put("delta", "已完成检查：`read_file` 成功，`shell_exec` 失败（exit code 1）。")
                                        }))
                                        append(encFrame(buildJsonObject {
                                            put("type", "turn_completed"); put("session_id", convId)
                                            put("final_text", "已完成检查：`read_file` 成功，`shell_exec` 失败（exit code 1）。")
                                        }))
                                        append("data: [DONE]\n\n")
                                    }
                                    writeHttpResponse(sock, "text/event-stream", sse)
                                }
                                2 -> {
                                    val sse = buildString {
                                        append(encFrame(buildJsonObject {
                                            put("type", "permission_requested")
                                            put("request_id", "perm-req-42")
                                            put("tool", "shell_exec")
                                            put("reason", "Run workspace build command under cautious policy")
                                            put("arguments", buildJsonObject { put("cmd", "rm -rf build-cache") })
                                        }))
                                        append("data: [DONE]\n\n")
                                    }
                                    writeHttpResponse(sock, "text/event-stream", sse)
                                }
                                else -> {
                                    val errJson = """{"error":{"code":"bad_request","message":"Malformed upstream payload"}}"""
                                    writeHttpResponse(sock, "application/json", errJson, statusCode = 400, reason = "Bad Request")
                                }
                            }
                        }
                        else -> writeHttpResponse(sock, "application/json", """{"error":"not_found"}""", statusCode = 404, reason = "Not Found")
                    }
                }
            }
        }

        val httpClient = HttpClient(CIO)
        try {
            val openAiProvider = OpenAiProvider(httpClient).apply {
                config = OpenAiProvider.Config(
                    baseUrl = "http://127.0.0.1:${openAiServer.localPort}/v1",
                    apiKey = "sk-loopback-test",
                    model = "mock-qwen3-reasoning",
                    executionCapabilities = ModelExecutionCapabilities(
                        toolCalls = true,
                        imageInput = false,
                        reasoning = true,
                        samplingParameters = true,
                    ),
                )
            }
            val webHostService = WebHostApiServiceImpl(httpClient, SseClient(httpClient), WebHostHttpClientFactory(httpClient))
            val hostBaseUrl = "http://127.0.0.1:${hostServer.localPort}"

            val now = 1_788_000_000_000L
            openJvmAndroidApplicationRuntime(dbFile).use { runtime ->
                runtime.createConversation(convId, "Loopback Multi-Turn E2E", now, now, """{"permissionProfile":"cautious"}""")

                val toolSpecs = listOf(
                    buildJsonObject {
                        put("type", "function")
                        put("function", buildJsonObject { put("name", "read_file"); put("description", "Read file") })
                    },
                    buildJsonObject {
                        put("type", "function")
                        put("function", buildJsonObject { put("name", "shell_exec"); put("description", "Run shell command") })
                    },
                )
                val turn1Events = openAiProvider.generateEventStream(
                    ModelInput(
                        messages = listOf(mapOf("role" to "user", "content" to "检查 README 并运行构建")),
                        tools = toolSpecs,
                    ),
                ).toList()

                val streamedReasoning = turn1Events.filterIsInstance<LlmStreamEvent.ReasoningDelta>().joinToString("") { it.text }
                val streamedTools = turn1Events.filterIsInstance<LlmStreamEvent.ToolCallDelta>()
                assertTrue(streamedReasoning.contains("第一步") && streamedReasoning.contains("第二步"))
                assertEquals(2, streamedTools.size)
                assertEquals("read_file", streamedTools[0].capabilityId)
                assertEquals("call_read_1", streamedTools[0].callId)
                assertEquals("shell_exec", streamedTools[1].capabilityId)
                assertEquals("call_shell_2", streamedTools[1].callId)
                assertEquals(LlmStreamEvent.Completed("tool_calls"), turn1Events.last())

                val turn1FinalEvents = openAiProvider.generateEventStream(
                    ModelInput(
                        messages = listOf(
                            mapOf("role" to "user", "content" to "检查 README 并运行构建"),
                            mapOf("role" to "tool", "name" to "read_file", "tool_call_id" to "call_read_1", "content" to """{"ok":true,"content":"# Nola v2"}"""),
                            mapOf("role" to "tool", "name" to "shell_exec", "tool_call_id" to "call_shell_2", "content" to """{"is_error":true,"exit_code":1,"stderr":"error[E0425]: cannot find value"}"""),
                        ),
                        tools = toolSpecs,
                    ),
                ).toList()
                val turn1Answer = turn1FinalEvents.filterIsInstance<LlmStreamEvent.TextDelta>().joinToString("") { it.text }
                assertTrue(turn1Answer.contains("工具执行汇总") && turn1Answer.contains("一小坨残差"))
                assertTrue(turn1FinalEvents.any { it is LlmStreamEvent.Usage && it.usage.totalTokens == 172 })
                assertEquals(LlmStreamEvent.Completed("stop"), turn1FinalEvents.last())
                assertEquals(2, openAiCapturedBodies.size)

                val v2Turn1Events = webHostService.v2StreamMessage(
                    hostBaseUrl = hostBaseUrl,
                    token = token,
                    conversationId = convId,
                    content = "检查 README 并运行构建",
                    permissionProfile = AndroidAgentPermissionMode.Cautious.wireValue,
                ).toList()
                assertTrue(v2Turn1Events.any { it is SseEvent.V2ReasoningDelta && it.delta.contains("两个本地工具") })
                val okTool = v2Turn1Events.filterIsInstance<SseEvent.V2ToolFinished>().single { it.callId == "call_read_1" }
                val failedTool = v2Turn1Events.filterIsInstance<SseEvent.V2ToolFinished>().single { it.callId == "call_shell_2" }
                assertFalse(okTool.isError)
                assertTrue(failedTool.isError)
                assertTrue(failedTool.summary.contains("exit code 1") && failedTool.summary.contains("stderr"))
                assertTrue(v2Turn1Events.filterIsInstance<SseEvent.V2TurnCompleted>().single().finalText.contains("已完成检查"))

                val v2Turn2Events = webHostService.v2StreamMessage(
                    hostBaseUrl = hostBaseUrl,
                    token = token,
                    conversationId = convId,
                    content = "清理构建缓存",
                    permissionProfile = AndroidAgentPermissionMode.Cautious.wireValue,
                ).toList()
                val permReq = v2Turn2Events.filterIsInstance<SseEvent.V2PermissionRequested>().single()
                assertEquals("perm-req-42", permReq.requestId)
                assertEquals("shell_exec", permReq.tool)
                assertFalse(permReq.allowSessionGrant)
                assertFalse(permReq.supportsIntervention)
                assertTrue(permReq.reason.contains("cautious"))

                val approvedResp = webHostService.v2RespondPermission(
                    hostBaseUrl = hostBaseUrl,
                    token = token,
                    conversationId = convId,
                    requestId = permReq.requestId,
                    allow = true,
                    scope = "once",
                )
                assertEquals(JsonPrimitive("approved"), approvedResp["decision"])
                assertEquals(JsonPrimitive(true), approvedResp["persisted"])

                val deniedResp = webHostService.v2RespondPermission(
                    hostBaseUrl = hostBaseUrl,
                    token = token,
                    conversationId = convId,
                    requestId = "perm-req-43",
                    allow = false,
                    scope = "once",
                )
                assertEquals(JsonPrimitive("denied"), deniedResp["decision"])

                val turn2Body = hostCapturedRequests.filter { it.first.contains("/messages ") }[1].second
                assertEquals(JsonPrimitive("cautious"), turn2Body?.get("permissionProfile"))
                assertEquals(JsonPrimitive("main_agent"), turn2Body?.get("expert_dispatch"))

                val openAiErr = runCatching {
                    openAiProvider.generateEventStream(
                        ModelInput(messages = listOf(mapOf("role" to "user", "content" to "Trigger HTTP 400"))),
                    ).toList()
                }.exceptionOrNull()
                assertTrue(openAiErr is LlmRequestException)
                val llmErr = openAiErr as LlmRequestException
                assertEquals(400, llmErr.statusCode)
                assertFalse(llmErr.retryable)
                assertEquals("context_length_exceeded", llmErr.code)

                val hostErr = runCatching {
                    webHostService.v2StreamMessage(
                        hostBaseUrl = hostBaseUrl,
                        token = token,
                        conversationId = convId,
                        content = "Trigger Host HTTP 400",
                    ).toList()
                }.exceptionOrNull()
                assertTrue(hostErr is SseStatusException && hostErr.statusCode == 400)

                val transcript = buildJsonArray {
                    add(buildJsonObject {
                        put("id", "m-u-1"); put("role", "user"); put("created_at_ms", now + 100)
                        put("parts", buildJsonArray {
                            add(buildJsonObject { put("id", "m-u-1:t"); put("kind", "text"); put("content_text", "检查 README 并运行构建") })
                        })
                    })
                    add(buildJsonObject {
                        put("id", "m-a-1"); put("role", "assistant"); put("created_at_ms", now + 200)
                        put("parts", buildJsonArray {
                            add(buildJsonObject { put("id", "m-a-1:r"); put("kind", "reasoning"); put("content_text", streamedReasoning) })
                            add(buildJsonObject { put("id", "m-a-1:t"); put("kind", "text"); put("content_text", turn1Answer) })
                        })
                    })
                    add(buildJsonObject {
                        put("id", "m-u-2"); put("role", "user"); put("created_at_ms", now + 300)
                        put("parts", buildJsonArray {
                            add(buildJsonObject { put("id", "m-u-2:t"); put("kind", "text"); put("content_text", "清理构建缓存") })
                        })
                    })
                    add(buildJsonObject {
                        put("id", "m-a-2"); put("role", "assistant"); put("created_at_ms", now + 400)
                        put("parts", buildJsonArray {
                            add(buildJsonObject { put("id", "m-a-2:t"); put("kind", "text"); put("content_text", "权限审批 perm-req-42: approved; perm-req-43: denied") })
                        })
                    })
                    add(buildJsonObject {
                        put("id", "m-u-3"); put("role", "user"); put("created_at_ms", now + 500)
                        put("parts", buildJsonArray {
                            add(buildJsonObject { put("id", "m-u-3:t"); put("kind", "text"); put("content_text", "Trigger HTTP 400") })
                        })
                    })
                    add(buildJsonObject {
                        put("id", "m-a-3"); put("role", "assistant"); put("created_at_ms", now + 600)
                        put("parts", buildJsonArray {
                            add(buildJsonObject { put("id", "m-a-3:t"); put("kind", "text"); put("content_text", "Error 400: ${llmErr.code}") })
                        })
                    })
                }
                runtime.execute(buildJsonObject {
                    put("type", "import_conversation_transcript")
                    put("input", buildJsonObject {
                        put("import_id", "imp-loopback-multiturn-1")
                        put("source", "loopback_e2e")
                        put("conversation_id", convId)
                        put("expected_message_count", 0)
                        put("messages", transcript)
                        put("imported_at_ms", now + 700)
                    })
                })
                runtime.putProductSetting("e2e.permission.last_decision", """{"request_id":"perm-req-42","decision":"approved","mode":"cautious"}""", now + 800)
            }

            openJvmAndroidApplicationRuntime(dbFile).use { reopened ->
                val conv = requireNotNull(reopened.loadConversation(convId))
                assertEquals("Loopback Multi-Turn E2E", conv.title)
                assertEquals(6, conv.messages.size)
                assertTrue(conv.messages[1].text.contains("工具执行汇总") && conv.messages[1].text.contains("一小坨残差"))
                assertTrue(conv.messages[3].text.contains("perm-req-42: approved") && conv.messages[3].text.contains("perm-req-43: denied"))
                assertTrue(conv.messages[5].text.contains("Error 400: context_length_exceeded"))

                val projection = reopened.loadConversationProjectionV1(convId)
                assertEquals(6, projection.messages.size)
                val persistedDecision = requireNotNull(reopened.productSetting("e2e.permission.last_decision"))
                assertTrue(persistedDecision.valueJson.contains("\"decision\":\"approved\""))
                assertTrue(persistedDecision.valueJson.contains("\"mode\":\"cautious\""))
            }
        } finally {
            httpClient.close()
            openAiServer.close()
            hostServer.close()
            openAiLoop.cancel(true)
            hostLoop.cancel(true)
            executor.shutdownNow()
            sandbox.deleteRecursively()
        }
    }

    // -------------------------------------------------------------------------
    // Shared Helpers
    // -------------------------------------------------------------------------

    private fun runWithMainTestDispatcher(
        block: suspend TestScope.(kotlinx.coroutines.test.TestDispatcher) -> Unit,
    ) {
        val dispatcher = StandardTestDispatcher()
        Dispatchers.setMain(dispatcher)
        try {
            runTest(dispatcher) { block(dispatcher) }
        } finally {
            Dispatchers.resetMain()
        }
    }

    private fun locateRepoRoot(): File =
        generateSequence(File(".").absoluteFile) { it.parentFile }
            .firstOrNull { File(it, "Cargo.toml").isFile && File(it, "apps/web").isDirectory }
            ?: error("Could not locate Nola repository root from ${File(".").absolutePath}")

    private fun createPrivateTempDir(prefix: String): File =
        Files.createTempDirectory(
            prefix,
            PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rwx------")),
        ).toFile()

    private fun findFreeLoopbackPort(): Int =
        ServerSocket(0, 1, InetAddress.getByName("127.0.0.1")).use { it.localPort }

    private fun runNolaCli(nolaBin: File, homeDir: File, workDir: File, args: List<String>): String {
        val pb = ProcessBuilder(listOf(nolaBin.absolutePath) + args)
        pb.directory(workDir)
        pb.redirectErrorStream(true)
        pb.environment().apply {
            put("HOME", homeDir.absolutePath)
            put("NO_PROXY", "127.0.0.1,localhost")
            put("no_proxy", "127.0.0.1,localhost")
        }
        val proc = pb.start()
        val output = proc.inputStream.bufferedReader(Charsets.UTF_8).readText()
        assertTrue("nola CLI timed out: $args", proc.waitFor(30, TimeUnit.SECONDS))
        assertEquals("nola CLI failed ($args): $output", 0, proc.exitValue())
        return output
    }

    private suspend fun waitForLiveHealth(
        client: HttpClient,
        baseUrl: String,
        proc: Process,
        logFile: File,
    ): JsonObject {
        val deadline = System.currentTimeMillis() + 15_000L
        var lastError: String? = null
        while (System.currentTimeMillis() < deadline) {
            if (!proc.isAlive) {
                val logs = logFile.takeIf(File::isFile)?.readText().orEmpty()
                error("nola web exited prematurely (code=${proc.exitValue()}): $logs")
            }
            val attempt = runCatching {
                val resp = client.get("$baseUrl/api/health")
                if (resp.status.value == 200) {
                    json.parseToJsonElement(resp.body<String>()).jsonObject
                } else {
                    lastError = "HTTP ${resp.status.value}"
                    null
                }
            }
            attempt.getOrNull()?.let { return it }
            attempt.exceptionOrNull()?.let { lastError = it.message }
            delay(150)
        }
        val logs = logFile.takeIf(File::isFile)?.readText().orEmpty()
        error("Timed out waiting for live nola web /api/health (lastError=$lastError). Logs:\n$logs")
    }

    private fun openJvmAndroidApplicationRuntime(dbFile: File): AndroidApplicationRuntime {
        ensureJniLoaded()
        val unsafeClass = Class.forName("sun.misc.Unsafe")
        val unsafeField = unsafeClass.getDeclaredField("theUnsafe").apply { isAccessible = true }
        val unsafe = unsafeField.get(null)
        val allocateInstance = unsafeClass.getMethod("allocateInstance", Class::class.java)
        val runtime = allocateInstance.invoke(unsafe, AndroidApplicationRuntime::class.java) as AndroidApplicationRuntime
        val handle = AgentCoreNative.nativeApplicationOpen(dbFile.absolutePath.encodeToByteArray())
        assertTrue("nativeApplicationOpen returned 0 for ${dbFile.absolutePath}", handle != 0L)

        fun setField(name: String, value: Any?) {
            val f = AndroidApplicationRuntime::class.java.getDeclaredField(name)
            f.isAccessible = true
            f.set(runtime, value)
        }
        setField("databaseFile", dbFile)
        setField("json", Json { ignoreUnknownKeys = true })
        setField("rwLock", java.util.concurrent.locks.ReentrantReadWriteLock())
        setField("handle", handle)
        setField("submissionJournal", ApplicationSubmissionJournal(File(dbFile.path + ".pending-commands.json")))
        setField("recoveredReceipts", mutableListOf<JsonObject>())
        return runtime
    }

    private fun seedKvRow(dbFile: File, key: String, valueJson: String, updatedAtMs: Long) {
        val pb = ProcessBuilder(
            "python3",
            "-c",
            "import sqlite3, sys; c=sqlite3.connect(sys.argv[1]); c.execute('INSERT OR REPLACE INTO kv(key, value_json, updated_at_ms) VALUES (?, ?, ?)', (sys.argv[2], sys.argv[3], int(sys.argv[4]))); c.commit(); c.close()",
            dbFile.absolutePath,
            key,
            valueJson,
            updatedAtMs.toString(),
        )
        pb.redirectErrorStream(true)
        val proc = pb.start()
        val out = proc.inputStream.bufferedReader(Charsets.UTF_8).readText()
        assertTrue("python3 sqlite3 seed timed out", proc.waitFor(10, TimeUnit.SECONDS))
        assertEquals("python3 sqlite3 seed failed: $out", 0, proc.exitValue())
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
            val process = ProcessBuilder(cmd).redirectErrorStream(true).start()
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

    private fun readHttpRequest(socket: Socket): Triple<String, Map<String, String>, String> {
        val rawIn = socket.getInputStream()
        val headerBuf = ByteArrayOutputStream()
        var state = 0
        while (true) {
            val b = rawIn.read()
            if (b < 0) break
            headerBuf.write(b)
            state = when {
                state == 0 && b == '\r'.code -> 1
                state == 1 && b == '\n'.code -> 2
                state == 2 && b == '\r'.code -> 3
                state == 3 && b == '\n'.code -> 4
                b == '\r'.code -> 1
                else -> 0
            }
            if (state == 4) break
        }
        val headerLines = headerBuf.toByteArray().toString(Charsets.ISO_8859_1).split("\r\n")
        val requestLine = headerLines.firstOrNull().orEmpty()
        val headers = mutableMapOf<String, String>()
        for (line in headerLines.drop(1)) {
            if (line.isEmpty()) break
            val sep = line.indexOf(':')
            if (sep > 0) headers[line.substring(0, sep).trim().lowercase()] = line.substring(sep + 1).trim()
        }
        val bodyBytes = if (headers["transfer-encoding"]?.contains("chunked", ignoreCase = true) == true) {
            val chunkOut = ByteArrayOutputStream()
            while (true) {
                val sizeLine = buildString {
                    while (true) {
                        val c = rawIn.read()
                        if (c < 0 || c == '\n'.code) break
                        if (c != '\r'.code) append(c.toChar())
                    }
                }.trim()
                val chunkSize = sizeLine.substringBefore(';').toIntOrNull(16) ?: 0
                if (chunkSize <= 0) break
                val chunk = ByteArray(chunkSize)
                var readTotal = 0
                while (readTotal < chunkSize) {
                    val n = rawIn.read(chunk, readTotal, chunkSize - readTotal)
                    if (n < 0) break
                    readTotal += n
                }
                chunkOut.write(chunk, 0, readTotal)
                rawIn.read()
                rawIn.read()
            }
            chunkOut.toByteArray()
        } else {
            val bodyLength = headers["content-length"]?.toIntOrNull() ?: 0
            val bytes = ByteArray(bodyLength)
            var offset = 0
            while (offset < bodyLength) {
                val read = rawIn.read(bytes, offset, bodyLength - offset)
                if (read < 0) break
                offset += read
            }
            bytes.copyOf(offset)
        }
        return Triple(requestLine, headers, bodyBytes.toString(Charsets.UTF_8))
    }

    private fun writeHttpResponse(
        socket: Socket,
        contentType: String,
        body: String,
        statusCode: Int = 200,
        reason: String = "OK",
    ) {
        val bytes = body.toByteArray(Charsets.UTF_8)
        val output = BufferedWriter(OutputStreamWriter(socket.getOutputStream(), Charsets.UTF_8))
        output.write(
            "HTTP/1.1 $statusCode $reason\r\n" +
                "Content-Type: $contentType\r\n" +
                "Connection: close\r\n" +
                "Content-Length: ${bytes.size}\r\n\r\n",
        )
        output.write(body)
        output.flush()
    }

    private fun sampleAction(id: String, enabled: Boolean) = ScheduledActionEntity(
        id = id,
        localUserId = "local",
        name = "Daily Digest",
        url = "https://example.com/rss",
        format = "rss",
        userPrompt = "Summarize",
        scheduleFrequency = "daily",
        enabled = enabled,
    )

    private class InMemoryScheduledActionRepository : ScheduledActionRepository {
        private val actions = MutableStateFlow<Map<String, ScheduledActionEntity>>(emptyMap())
        var failDelete: Boolean = false

        override fun observeAll(): Flow<List<ScheduledActionEntity>> = actions.map { it.values.toList() }
        override fun observeLatestPerAction(): Flow<List<ExecutionResultEntity>> = MutableStateFlow(emptyList())
        override suspend fun getAll(): List<ScheduledActionEntity> = actions.value.values.toList()
        override suspend fun getById(id: String): ScheduledActionEntity? = actions.value[id]
        override suspend fun create(action: ScheduledActionEntity) {
            actions.value = actions.value + (action.id to action)
        }
        override suspend fun delete(id: String) {
            if (failDelete) throw IllegalStateException("db delete boom")
            actions.value = actions.value - id
        }
        override suspend fun setEnabled(id: String, enabled: Boolean) {
            val current = actions.value[id] ?: error("missing")
            actions.value = actions.value + (id to current.copy(enabled = enabled))
        }
        override suspend fun getResult(id: String): ExecutionResultEntity? = null
        override suspend fun disableCompletedOccurrence(action: ScheduledActionEntity, definitionRevision: Long) = Unit
        override suspend fun getResults(actionId: String): List<ExecutionResultEntity> = emptyList()
        override suspend fun getRecentResults(limit: Int): List<ExecutionResultEntity> = emptyList()
        override fun observeRecentResults(limit: Int): Flow<List<ExecutionResultEntity>> = MutableStateFlow(emptyList())
        override suspend fun recordResult(result: ExecutionResultEntity) = Unit
    }
}

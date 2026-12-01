// SPDX-License-Identifier: Apache-2.0
package com.nola

import com.nola.core.AndroidAgentPermissionRequest
import com.nola.data.remote.api.RemoteSubmissionIdentity
import com.nola.data.remote.api.RemoteSubmissionPhase
import com.nola.data.remote.api.RemoteSubmissionReceipt
import com.nola.domain.model.HostAgentPermissionRequest
import com.nola.domain.model.ProcessingState
import com.nola.llm.local.DeviceModelStore
import com.nola.ui.components.normalizeLatexForMarkwon
import com.nola.ui.screen.chat.ChatPermissionSession
import com.nola.ui.screen.chat.ChatUiState
import com.nola.ui.screen.chat.CompactionSourceStatus
import com.nola.ui.screen.chat.V2StreamDeltaCoalescer
import com.nola.ui.screen.chat.V2UserQuestionPrompt
import com.nola.ui.screen.chat.enqueueV2UserQuestion
import com.nola.ui.screen.chat.pendingPermissionNavigation
import com.nola.ui.screen.chat.restoreFailedHostPermissionIfCurrent
import com.nola.ui.screen.chat.submitV2UserQuestionResponse
import java.io.IOException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidP1BugFixesTest {

    // BUG-11: normalizeLatexForMarkwon must preserve currency & shell prose while normalizing real math.
    @Test
    fun normalizeLatexPreservesCurrencyAndShellVarsWhileKeepingRealMath() {
        // Currency prose must never be corrupted into $$...$$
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

        // Shell variable expressions must never be corrupted into $$...$$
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

        // Mixed currency + real math on the same line: currency untouched, real math normalized
        val mixed = normalizeLatexForMarkwon("Price is $10 and formula is \$x + y = 10\$.")
        assertEquals("Price is $10 and formula is \$\$x + y = 10\$\$.", mixed)

        // Genuine inline & display math continues to normalize cleanly
        assertEquals("Energy \$\$E = mc^2\$\$ holds.", normalizeLatexForMarkwon("Energy \$E = mc^2\$ holds."))
        assertEquals("Fraction \$\$\\frac{1}{2}\$\$ value", normalizeLatexForMarkwon("Fraction \$\\frac{1}{2}\$ value"))
        assertEquals("令\$\$x=1\$\$且\$\$y=2\$\$成立", normalizeLatexForMarkwon("令\$x=1\$且\$y=2\$成立"))
        assertEquals("The \$\$n\$\$-th element", normalizeLatexForMarkwon("The \$n\$-th element"))
        assertEquals("Inline \$\$a + b\$\$ end", normalizeLatexForMarkwon("Inline \\(a + b\\) end"))
    }

    // BUG-12: V2StreamDeltaCoalescer flushes first token immediately, batches rapid tokens, and flushes on demand.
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

        // First reasoning token flushes immediately
        coalescer.appendReasoning("Think", this, stateFlow)
        assertEquals("Think", stateFlow.value.thinking)
        assertFalse(stateFlow.value.thinkingFinished)

        // Rapid reasoning deltas within 28ms coalesce in StringBuilder
        fakeClockMs += 5L
        coalescer.appendReasoning("ing", this, stateFlow)
        fakeClockMs += 5L
        coalescer.appendReasoning("...", this, stateFlow)
        assertEquals("Think", stateFlow.value.thinking)

        // First text token flushes immediately along with buffered reasoning
        fakeClockMs += 5L
        coalescer.appendText("Hello", this, stateFlow)
        assertEquals("Thinking...", stateFlow.value.thinking)
        assertEquals("Hello", stateFlow.value.currentResponse)
        assertTrue(stateFlow.value.thinkingFinished)

        // Rapid subsequent text tokens within cadence window batch together
        fakeClockMs += 4L
        coalescer.appendText(" ", this, stateFlow)
        fakeClockMs += 4L
        coalescer.appendText("world", this, stateFlow)
        fakeClockMs += 4L
        coalescer.appendText("!", this, stateFlow)
        assertEquals("Hello", stateFlow.value.currentResponse)

        // Explicit flush (e.g. tool start or turn completion) drains buffered deltas immediately
        coalescer.flush(stateFlow)
        assertEquals("Hello world!", stateFlow.value.currentResponse)

        delay(20)
        // Must have produced far fewer emissions than the 7 individual deltas
        val deltaEmissions = emissionCount - baselineEmissions
        assertTrue("Expected coalesced emissions <= 4, got $deltaEmissions", deltaEmissions <= 4)
        collector.cancel()
    }

    // BUG-13 & BUG-14: PendingPermissionNavigation accounts for all header & V2 cards before permission cards.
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
            compactionSourceStatus = CompactionSourceStatus.Loading, // +1
            rejectedQueuedUiAction = rejectedAction,                 // +1 (matching convId)
            v2CompactionSummary = "Compacted 12 messages",           // +1
            v2UiSurfaces = surfaces,                                 // +2
            pendingUserQuestions = listOf(question),                 // +1
            pendingUserQuestion = question,
            pendingPermissionRequests = listOf(hostPerm),
            permissionRequest = hostPerm,
        )

        // Expected index before host_permission_perm-1:
        // emptyState(0, because messages=3) + compactionSourceStatus(1) + rejectedUiAction(1)
        // + uiSurfaceFailure(1) + messages(3) + v2CompactionSummary(1) + v2UiSurfaces(2) + v2UserQuestion(1) = 10
        // (chat-transcript-tail is at the very end of the LazyColumn, AFTER permission cards)
        val target = stateWithAllOptionalItems.pendingPermissionNavigation(
            messageCount = 3,
            hasUiSurfaceFailure = true,
        )
        assertNotNull(target)
        assertEquals(10, target!!.itemIndex)
        assertEquals("host_permission_perm-1", target.itemKey)
        assertEquals(1, target.count)
        assertEquals("run_shell", target.toolName)

        // When rejectedQueuedUiAction belongs to a DIFFERENT conversation and no V2 cards exist:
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
            rejectedQueuedUiAction = rejectedAction, // different convId -> +0
            agentPermissionRequest = localPerm,
        )
        // emptyState(1, because messageCount=0 && !isGenerating) + everything else(0) = 1
        val localTarget = minimalEmptyIdleState.pendingPermissionNavigation(
            messageCount = 0,
            hasUiSurfaceFailure = false,
        )
        assertNotNull(localTarget)
        assertEquals(1, localTarget!!.itemIndex)
        assertEquals("local_agent_permission_local-1", localTarget.itemKey)
    }

    // BUG-15: Concurrent V2 user questions queue without overwrite, handle missing config, and recover on failure.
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

        // Start from Idle to verify failure restores prior processingState cleanly
        val stateFlow = MutableStateFlow(state.copy(processingState = ProcessingState.Idle))

        // 1. Missing configuration surfaces error and does NOT stick submittingUserQuestionId or Streaming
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

        // 2. Network failure restores prior processingState, surfaces error, resets submittingUserQuestionId, keeps Q1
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

        // 3. Successful submission removes Q1 and advances Q2 to head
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

    // BUG-16: resolvePermission failure recovery must restore requests even when request.sessionId is null.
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

        // When user has switched away to a different conversation, failed submission must NOT pollute it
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

    // BUG-18: DeviceModelStore download progress throttling avoids emitting on every 8KB chunk while guaranteeing 100%.
    @Test
    fun deviceModelDownloadProgressThrottlesRapidChunksAndEmitsFinal100Percent() {
        val total = 1_000_000_000L // 1 GB
        // First chunk always emits
        assertTrue(
            DeviceModelStore.shouldEmitDownloadProgress(
                downloadedBytes = 8_192L,
                totalBytes = total,
                nowMs = 1_000L,
                lastEmittedTimeMs = Long.MIN_VALUE,
                lastEmittedFraction = -1f,
            )
        )
        // 8KB later after 10ms (<100ms and <0.5% delta) is suppressed
        assertFalse(
            DeviceModelStore.shouldEmitDownloadProgress(
                downloadedBytes = 16_384L,
                totalBytes = total,
                nowMs = 1_010L,
                lastEmittedTimeMs = 1_000L,
                lastEmittedFraction = 8_192f / total.toFloat(),
            )
        )
        // >= 100ms elapsed emits
        assertTrue(
            DeviceModelStore.shouldEmitDownloadProgress(
                downloadedBytes = 16_384L,
                totalBytes = total,
                nowMs = 1_100L,
                lastEmittedTimeMs = 1_000L,
                lastEmittedFraction = 8_192f / total.toFloat(),
            )
        )
        // >= 0.5% delta emits even before 100ms
        assertTrue(
            DeviceModelStore.shouldEmitDownloadProgress(
                downloadedBytes = 6_000_000L,
                totalBytes = total,
                nowMs = 1_010L,
                lastEmittedTimeMs = 1_000L,
                lastEmittedFraction = 0f,
            )
        )
        // Final 100% always emits even immediately after prior emit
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
}

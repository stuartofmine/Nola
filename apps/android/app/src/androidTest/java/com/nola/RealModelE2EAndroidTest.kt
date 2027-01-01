// SPDX-License-Identifier: AGPL-3.0-only
package com.nola

import com.nola.core.AndroidAgentPermissionMode

import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.graphics.Bitmap
import android.graphics.Color as AndroidColor
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.getValue
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.performScrollToIndex
import com.nola.ui.screen.chat.ChatTranscriptMessageIds
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isEnabled
import androidx.compose.ui.test.isPopup
import androidx.compose.ui.test.isSelected
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.click
import androidx.compose.ui.test.swipeDown
import androidx.compose.ui.test.swipeLeft
import android.provider.MediaStore.Images.Media
import android.view.accessibility.AccessibilityNodeInfo
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import androidx.compose.ui.unit.width
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.nola.core.AgentCoreNative
import com.nola.data.repository.AndroidDataSourceReader
import com.nola.data.repository.AndroidDataSourceRepository
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.domain.model.DataSourceAccessPolicy
import com.nola.domain.model.UnifiedDataSourceKind
import com.nola.ui.screen.scheduled.ScheduledActionsViewModel
import com.nola.work.ScheduledActionSources
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.CanonicalModelProfile
import com.nola.data.local.ModelProfileTarget
import com.nola.data.local.ModelEditConflict
import com.nola.data.local.DuplicateModelRoute
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.local.security.SecureTokenStore
import com.nola.data.repository.toConfiguredModelInfo
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.StructuredMemoryRecord
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.ui.components.StreamingMarkdownPresentedTextKey
import com.nola.ui.components.ThinkingBlock
import com.nola.ui.components.ThinkingBodyVisibleCharactersKey
import com.nola.ui.screen.chat.AndroidChatAttachment
import com.nola.ui.screen.chat.AndroidInlinePreviewRequest
import com.nola.ui.screen.chat.CHAT_STREAMING_MARKDOWN_TEST_TAG
import com.nola.ui.screen.chat.ChatComposerGenerationActiveKey
import com.nola.ui.screen.chat.ChatStreamingMarkdownSourceKey
import com.nola.ui.screen.chat.ChatUiState
import com.nola.ui.screen.chat.ConversationAccessSheet
import com.nola.ui.screen.chat.ConversationResourcesPanel
import com.nola.ui.screen.chat.HistoricalPartRuntimeEntryPoint
import com.nola.ui.screen.chat.attachmentMessageMeta
import com.nola.ui.screen.chat.requireIsolatedProductTestUser
import com.nola.ui.screen.models.MODEL_ROW_TEST_TAG_PREFIX
import com.nola.ui.screen.models.subagentRoutingUsesHost
import com.nola.domain.model.HostAgentToolEvent
import com.nola.ui.screen.chat.HostToolTimeline
import com.nola.ui.theme.NolaTheme
import dagger.hilt.android.EntryPointAccessors
import java.io.File
import java.util.UUID
import kotlin.random.Random
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.rules.TestRule
import org.junit.runners.model.Statement
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Product navigation and real-model conversational flows run separately so one failure cannot
 * hide navigation regressions. The controlled permission retry and rendering fixtures exercise
 * components and are reported separately from the live paired-Host flow.
 */
@RunWith(AndroidJUnit4::class)
class RealModelE2EAndroidTest {
    private val historyId = UUID.randomUUID().toString()

    // Seed before the activity opens the Hilt singleton. The platform SQLite
    // driver and Rust must never write this WAL concurrently in one process.
    @get:Rule(order = 0)
    val historyFixture = TestRule { base, description ->
        if (description.methodName !in setOf("testLongHistoryPaging", "tableFormattingInSavedConversation", "automationActivityReadsWithoutComposer")) base else object : Statement() {
            override fun evaluate() {
                when (description.methodName) {
                    "automationActivityReadsWithoutComposer" -> seedAutomationHistory()
                    "tableFormattingInSavedConversation" -> seedChatHistory(table = true)
                    else -> seedChatHistory(table = false)
                }
                base.evaluate()
            }
        }
    }

    @get:Rule(order = 1)
    val composeRule = createAndroidComposeRule<MainActivity>()

    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    private val context: Context get() = instrumentation.targetContext
    private val primaryNavigation: SemanticsMatcher
        get() = hasTestTag("navigation.bottom") or hasTestTag("navigation.side.compact") or hasTestTag("navigation.side.expanded")

    private data class RealModelFixture(
        val endpoint: String,
        val model: String,
        val apiKey: String,
        val protocol: String,
    )

    @Test
    fun testRealModelChatAndAllScreens() {
        val fixture = loadRealModelFixture()
        assumeTrue(
            "Skipping real-model E2E: provide realLlmEndpoint/realLlmModel/realLlmApiKey instrumentation args or /data/local/tmp/nola-real-llm-e2e.json",
            fixture != null,
        )
        val activeFixture = requireNotNull(fixture)
        requireIsolatedProductTestUser(context)

        composeRule.activityRule.scenario.onActivity { activity ->
            activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }

        val appCtx = context.applicationContext
        val runtime = EntryPointAccessors.fromApplication(appCtx, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
        val secureTokens = SecureTokenStore(appCtx)
        val preferences = PreferenceDataStore(appCtx, secureTokens)
        val memoryProfile = MemoryProfileDataStore(appCtx, secureTokens, runtime)
        val sourceUrl = InstrumentationRegistry.getArguments().getString("realLlmSourceUrl")
        val sourceId = "android-access-audit"
        runBlocking {
            sourceUrl?.let { url ->
                val client = io.ktor.client.HttpClient(io.ktor.client.engine.cio.CIO)
                try {
                    val repository = com.nola.data.repository.AndroidDataSourceRepository(memoryProfile, com.nola.data.repository.AndroidDataSourceReader(client))
                    val source = com.nola.domain.model.CustomDataSourceConfig(
                        id = sourceId, name = "Synthetic bulletin", location = url,
                        accessPolicy = com.nola.domain.model.DataSourceAccessPolicy.ConversationOptIn,
                    )
                    repository.validateAndUpsert(source)
                    repository.validateAndUpsert(source.copy(id = "$sourceId-local", name = "Local sample",
                        location = "$url?localOnly=1", allowCloudContext = false,
                        accessPolicy = com.nola.domain.model.DataSourceAccessPolicy.DefaultEnabled))
                } finally { client.close() }
            }
            preferences.setOnboardingCompleted()
            if (InstrumentationRegistry.getArguments().getString("realLlmToolCalls") == "true") {
                preferences.setAgentModeEnabled(InstrumentationRegistry.getArguments().getString("realLlmWebAccess") != "true")
            }
            configureRealLanModel(runtime, secureTokens, memoryProfile, preferences, activeFixture)
        }
        waitForWorkspaceReady()

        // 1. Models screen: confirm real LAN model is visible & active -> android-01-models.png
        selectTab(R.string.tab_connections)
        composeRule.onNodeWithTag("connections.section.0").performProductClick().assertIsSelected()
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodesWithTag("models.refresh", useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
        }
        val modelTag = MODEL_ROW_TEST_TAG_PREFIX + activeFixture.model
        if (composeRule.onAllNodesWithTag(modelTag, useUnmergedTree = true).fetchSemanticsNodes().isEmpty()) {
            composeRule.onNodeWithTag("models.refresh").performProductClick()
        }
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodesWithTag(modelTag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
        }
        confirmFixtureCapabilitiesIfPresent(activeFixture.model)
        composeRule.onNodeWithTag(modelTag, useUnmergedTree = true).performProductScrollTo().performProductClick()
        val selectedMatcher = hasContentDescription(context.getString(R.string.models_selected)) and hasAnyAncestor(hasTestTag(modelTag))
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodes(selectedMatcher, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
        }
        captureScreenshot("android-01-models.png")

        composeRule.onNode(primaryNavigation).assertIsDisplayed()

        // Verify a fresh calculation, a context-dependent follow-up, and a rewind to the original user turn.
        selectTab(R.string.tab_chat)
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodesWithTag("chat.conversations.new").fetchSemanticsNodes().isNotEmpty()
        }
        val newChat = composeRule.onNodeWithTag("chat.conversations.new")
        val newChatBounds = newChat.getUnclippedBoundsInRoot()
        assertTrue("New chat must have a full-size target", newChatBounds.height >= 48.dp)
        val search = composeRule.onNodeWithTag("chat.conversations.search")
        if (runtime.listConversations().isEmpty()) {
            search.assertDoesNotExist()
            composeRule.onNodeWithText(context.getString(R.string.conversations_empty_message)).assertIsDisplayed()
        } else {
            val searchBounds = search.assertIsDisplayed().getUnclippedBoundsInRoot()
            assertTrue("New chat must sit above search", newChatBounds.bottom <= searchBounds.top)
        }
        newChat.assertIsDisplayed().performTouchInput { click() }
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodes(hasTestTag("chat.composer.input") and isEnabled()).fetchSemanticsNodes().isNotEmpty()
        }

        val priorSessions = runtime.listConversations().map { it.id }.toSet()
        if (InstrumentationRegistry.getArguments().getString("realLlmGithubSkill") == "true") {
            val url = "https://github.com/anthropics/skills/blob/main/skills/brand-guidelines/SKILL.md"
            fun send(prompt: String) {
                composeRule.onNodeWithTag("chat.composer.input").performProductInput(prompt)
                composeRule.onNode(hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()).performProductClick()
            }
            send("Use the on-device GitHub Skill installation tool to install $url on this Android device. Reply INSTALLED_ON_PHONE once successful.")
            val approve = hasText(context.getString(R.string.permission_action_allow_once)) and isEnabled()
            composeRule.waitUntil(45_000) { composeRule.onAllNodes(approve).fetchSemanticsNodes().isNotEmpty() }
            captureScreenshot("android-skill-consent.png")
            composeRule.onNode(approve).performProductClick()
            awaitRealReply("INSTALLED_ON_PHONE")
            val skill = runBlocking { memoryProfile.skills() }.single { "brand-guidelines" in it.content && it.enabled }
            val color = Regex("#[0-9a-fA-F]{6}").findAll(skill.content).map { it.value }.first { it.equals("#d97757", true) }
            val conversation = runtime.listConversations().single { it.id !in priorSessions }.id
            send("In this conversation invoke the newly installed Skill using its exact local catalog ID. What is its orange accent color? Reply with the lowercase hex code from the Skill.")
            awaitRealReply(color.lowercase())
            assertEquals(conversation, runtime.listConversations().single { it.id !in priorSessions }.id)
            captureScreenshot("android-skill-invoked.png")
            return
        }
        if (InstrumentationRegistry.getArguments().getString("realLlmWebAccess") == "true") {
            fun sendAndAwait(prompt: String, marker: String) {
                composeRule.onNodeWithTag("chat.composer.input").performProductInput(prompt)
                composeRule.onNode(hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()).performProductClick()
                awaitRealReply(marker)
            }
            fun openAccess() {
                openConversationAccessMenu()
                try {
                    composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag("chat.access.web").fetchSemanticsNodes().size == 1 }
                } catch (e: AssertionError) {
                    captureScreenshot("android-access-open-failure.png")
                    throw e
                }
            }
            fun closeAccess() {
                InstrumentationRegistry.getInstrumentation().sendKeyDownUpSync(android.view.KeyEvent.KEYCODE_BACK)
                composeRule.waitUntil(5_000) { composeRule.onAllNodesWithTag("chat.access.web").fetchSemanticsNodes().isEmpty() }
            }
            openAccess()
            composeRule.onNodeWithTag("chat.access.web").assertIsOn()
            composeRule.onNodeWithTag("chat.access.memory").performProductClick()
            composeRule.waitUntil(5_000) {
                composeRule.onAllNodes(hasTestTag("chat.access.memory") and androidx.compose.ui.test.isOff()).fetchSemanticsNodes().isNotEmpty()
            }
            fun switchSource(on: Boolean) {
                val node = composeRule.onNodeWithTag("chat.access.source.data_source:$sourceId")
                if (on) node.assertIsOff() else node.assertIsOn()
                node.performProductScrollTo().performProductClick()
                val expected = if (on) androidx.compose.ui.test.isOn() else androidx.compose.ui.test.isOff()
                composeRule.waitUntil(10_000) {
                    composeRule.onAllNodes(hasTestTag("chat.access.source.data_source:$sourceId") and expected).fetchSemanticsNodes().size == 1
                }
            }
            if (sourceUrl != null) {
                composeRule.onNodeWithTag("chat.access.source.data_source:$sourceId-local").assertIsNotEnabled().assertIsOff()
                switchSource(true)
            }
            assertEquals(priorSessions, runtime.listConversations().map { it.id }.toSet())
            captureScreenshot("android-access-enabled.png")
            closeAccess()
            val query = "帮我查一下 2024 年 CCF 国际 AIOps 挑战赛冠军是谁？附上报道链接，最后写 SEARCH_COMPLETE。"
            sendAndAwait(query, "SEARCH_COMPLETE")
            val id = runtime.listConversations().single { it.id !in priorSessions }.id
            assertTrue("memory" in runtime.conversationAccess(id).blockedGroups)
            val answer = requireNotNull(runtime.loadConversation(id)).messages.last { it.role == "assistant" }.text
            assertTrue("No source in search answer", "https://" in answer || "http://" in answer)
            captureScreenshot("android-access-search-reply.png")
            openAccess()
            if (sourceUrl != null) {
                switchSource(false)
                captureScreenshot("android-access-source-off.png")
                closeAccess()
                sendAndAwait("请仅回复 SOURCE_CHECKED。", "SOURCE_CHECKED")
                openAccess()
                switchSource(true)
            }
            composeRule.onNodeWithTag("chat.access.web").performProductClick()
            composeRule.waitUntil(5_000) { "web" in runtime.conversationAccess(id).blockedGroups }
            composeRule.onNodeWithTag("chat.access.web").assertIsOff()
            if (sourceUrl != null) {
                val unavailable = hasTestTag("chat.access.source.data_source:$sourceId") and androidx.compose.ui.test.isNotEnabled()
                composeRule.waitUntil(10_000) { composeRule.onAllNodes(unavailable).fetchSemanticsNodes().size == 1 }
                composeRule.onNode(unavailable).assertIsOff()
            }
            assertTrue("web_search" in runtime.conversationAccess(id).blockedTools)
            assertTrue("personal_intelligence" in runtime.conversationAccess(id).blockedContextKinds)
            captureScreenshot("android-access-web-off.png")
            closeAccess()
            sendAndAwait("再帮我查一下 Kotlin 的官方网站。如果现在不能联网，直接说明，最后写 ACCESS_CHECKED。", "ACCESS_CHECKED")
            captureScreenshot("android-access-denied-reply.png")
            composeRule.onNodeWithTag("chat.conversation.back").performProductClick()
            composeRule.onNodeWithTag("chat.conversations.new").performProductClick()
            openAccess()
            composeRule.onNodeWithTag("chat.access.web").assertIsOn()
            composeRule.onNodeWithTag("chat.access.memory").assertIsOn()
            if (sourceUrl != null) composeRule.onNodeWithTag("chat.access.source.data_source:$sourceId").assertIsOff()
            captureScreenshot("android-access-other-conversation.png")
            assertTrue("web" in runtime.conversationAccess(id).blockedGroups)
            return
        }
        val left = Random.nextInt(120, 250)
        val right = Random.nextInt(30, 90)
        val expectedMarker = (left * right).toString()
        val prompt = "计算 $left × $right。只输出结果的十进制数字，例如 6 × 7 只输出 42。不要重复题目、添加标点或调用工具。"
        composeRule.onNodeWithTag("chat.composer.input").performProductInput(prompt)
        val sendMatcher = hasContentDescription(context.getString(R.string.chat_send))
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodes(sendMatcher and isEnabled()).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNode(sendMatcher).performProductClick()

        awaitRealReply(expectedMarker)
        assertChatMessageAndComposerGeometry()
        assertTrue(
            "Permission state must not stay stuck checking after real-model reply",
            composeRule.onAllNodesWithText(context.getString(R.string.chat_permission_state_checking), useUnmergedTree = true)
                .fetchSemanticsNodes().isEmpty(),
        )
        captureScreenshot("android-02-chat-real-reply.png")

        val owner = runtime.listConversations().single { it.id !in priorSessions }.id
        val originalUser = requireNotNull(runtime.loadConversation(owner)).messages.single { it.role == "user" }
        val laterMarker = (left * right + 37).toString()
        composeRule.onNodeWithTag("chat.composer.input").performProductInput("Add 37 to your previous answer. Reply with the integer only.")
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodes(sendMatcher and isEnabled()).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNode(sendMatcher).performProductClick()
        awaitRealReply(laterMarker)
        assertEquals(4, requireNotNull(runtime.loadConversation(owner)).messages.size)
        val editOriginal = hasTestTag("chat.message.edit." + originalUser.id)
        composeRule.onNodeWithTag("chat-transcript-list").performTouchInput { swipeDown() }
        composeRule.waitForIdle()
        val followLatest = composeRule.onAllNodesWithTag("chat.transcript.followLatest").fetchSemanticsNodes()
        followLatest.singleOrNull()?.let { node ->
            val size = with(composeRule.density) { 48.dp.toPx() }
            assertTrue("Jump to latest covers history actions", node.boundsInRoot.width <= size + 1 && node.boundsInRoot.height <= size + 1)
        }
        captureScreenshot("android-earlier-turn.png")
        composeRule.onNode(editOriginal).performProductClick()
        val editedMarker = (left + right).toString()
        val editedPrompt = "计算 $left + $right。只输出结果的十进制数字，不要重复题目、添加标点或调用工具。"
        val editor = hasTestTag("chat.message.editor.input") and isEnabled()
        composeRule.waitUntil(15_000) { composeRule.onAllNodes(editor).fetchSemanticsNodes().size == 1 }
        composeRule.onNode(editor).performTextReplacement(editedPrompt)
        composeRule.onNodeWithTag("chat.message.editor.submit").performProductClick()
        awaitRealReply(editedMarker)
        assertChatMessageAndComposerGeometry()
        val revised = requireNotNull(runtime.loadConversation(owner)).messages
        assertEquals(listOf("user", "assistant"), revised.map { it.role })
        assertEquals(editedPrompt, revised.first().text)
        assertTrue(revised.last().text.contains(editedMarker))
        assertEquals(setOf(owner), runtime.listConversations().map { it.id }.toSet() - priorSessions)
        captureScreenshot("android-edited-reply.png")

    }

    @Test
    fun workspaceNavigationAndCapabilityEdits() = verifyWorkspaceCapabilities(null)

    @Test
    fun savedKnowledgeIncludesWikiOnlyChats() {
        requireIsolatedProductTestUser(context)
        waitForWorkspaceReady()
        val runtime = EntryPointAccessors.fromApplication(
            context.applicationContext, HistoricalPartRuntimeEntryPoint::class.java,
        ).applicationRuntime()
        val now = System.currentTimeMillis()
        fun create(title: String, knowledge: String? = null): String {
            val id = UUID.randomUUID().toString()
            runtime.createConversation(id, title, now, now, null)
            if (knowledge != null) {
                val header = runtime.listRootConversationHeaders().single { it.id == id }
                runtime.patchConversationConfiguration(id, requireNotNull(header.configurationRevision),
                    """{"knowledge":$knowledge}""").requireCommitted()
            }
            return id
        }
        val empty = create("No notes")
        val wiki = create("First launch", """{"keyPointsMarkdown":"","wikiMarkdown":"Release code LIME-4241"}""")
        val both = create("Meeting", """{"keyPointsMarkdown":"Friday","wikiMarkdown":"Check the files"}""")
        selectTab(R.string.tab_workbench)
        composeRule.onNodeWithTag("workbench.library").performProductClick()
        composeRule.onNodeWithTag("information.category.4").performProductScrollTo().performProductClick()
        val search = composeRule.onNodeWithTag("knowledge.search")
        fun visible(id: String) = composeRule.onAllNodesWithTag("knowledge.open.$id").fetchSemanticsNodes().isNotEmpty()
        composeRule.waitUntil(15_000) { visible(wiki) && visible(both) }
        assertFalse(visible(empty))
        search.performTextReplacement("LIME-4241")
        composeRule.waitUntil(5_000) { visible(wiki) && !visible(both) }
        composeRule.onNodeWithText("First launch").performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.chat_conversation_wiki)).assertIsDisplayed()
        captureScreenshot("android-knowledge-wiki.png")
        search.performTextReplacement("Friday")
        composeRule.waitUntil(5_000) { visible(both) && !visible(wiki) }
        composeRule.onNodeWithText("Meeting").performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.chat_conversation_wiki)).assertIsDisplayed()
        captureScreenshot("android-knowledge-both.png")
        search.performTextReplacement("no result")
        composeRule.onNodeWithText(context.getString(R.string.notifications_clear_search)).performProductClick()
        composeRule.waitUntil(5_000) { visible(wiki) && visible(both) }
    }

    @Test
    fun workspaceMcpExecutesRemoteTool() {
        val endpoint = InstrumentationRegistry.getArguments().getString("testMcpUrl")
        assumeTrue("Provide a QA MCP endpoint with the reverse_text tool", !endpoint.isNullOrBlank())
        verifyWorkspaceCapabilities(requireNotNull(endpoint))
    }

    private fun verifyWorkspaceCapabilities(mcpEndpoint: String?) {
        requireIsolatedProductTestUser(context)
        waitForWorkspaceReady()
        // 3. Activity tab -> android-03-activity.png
        selectTab(R.string.tab_workbench)
        composeRule.onNodeWithTag("workbench.activity").assertIsSelected()
        val automationFilter = composeRule.onNodeWithText(context.getString(R.string.activity_tab_automation))
        automationFilter.performProductClick().assertIsSelected()
        composeRule.onNodeWithText(context.getString(R.string.activity_all)).performProductClick().assertIsSelected()
        captureScreenshot("android-03-activity.png")

        // 4. Information / Library tab (Sources, Memory) -> android-04-information.png
        composeRule.onNodeWithTag("workbench.library").performProductClick().assertIsSelected()
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodes(hasTestTag("information.overview") or hasTestTag("data.workspace"))
                .fetchSemanticsNodes().isNotEmpty()
        }
        captureScreenshot("android-04-information.png")
        if (composeRule.onAllNodesWithTag("information.overview").fetchSemanticsNodes().isNotEmpty()) {
            composeRule.onNodeWithTag("information.category.4").performProductClick()
            composeRule.onNodeWithTag("information.knowledge").assertIsDisplayed()
            captureScreenshot("android-knowledge-overview.png")
            instrumentation.sendKeyDownUpSync(android.view.KeyEvent.KEYCODE_BACK)
            composeRule.onNodeWithTag("information.overview").assertIsDisplayed()
        }

        // 5. Settings root & Capabilities (Skills / MCP / Experts) -> android-05-settings.png, android-06-capabilities.png
        selectTab(R.string.tab_settings)
        val capabilitiesLabel = context.getString(R.string.settings_capabilities)
        if (composeRule.onAllNodesWithText(capabilitiesLabel, useUnmergedTree = true).fetchSemanticsNodes().isEmpty()) {
            val backButton = hasContentDescription(context.getString(R.string.common_back))
            if (composeRule.onAllNodes(backButton, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()) {
                composeRule.onAllNodes(backButton, useUnmergedTree = true)[0].performProductClick()
            } else {
                composeRule.activityRule.scenario.onActivity { it.onBackPressedDispatcher.onBackPressed() }
            }
        }
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodesWithText(capabilitiesLabel, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
        }
        captureScreenshot("android-05-settings.png")

        if (mcpEndpoint == null) {
            composeRule.onNodeWithText(context.getString(R.string.chat_experts)).performProductScrollTo().performProductClick()
            val create = hasTestTag("expert.create") and isEnabled()
            composeRule.waitUntil(10_000) { composeRule.onAllNodes(create).fetchSemanticsNodes().isNotEmpty() }
            composeRule.onNode(create).performProductClick()
            val expertName = "QA editor " + UUID.randomUUID().toString().take(8)
            val swatches = listOf("red", "orange", "yellow", "green", "teal", "blue", "purple", "pink")
                .map { composeRule.onNodeWithTag("expert.editor.color.$it").assertIsDisplayed() }
            val palette = swatches.map { it.getUnclippedBoundsInRoot() }
            assertTrue(palette.all { it.width >= 47.dp && it.height >= 47.dp })
            assertEquals(1, palette.groupingBy { it.top }.eachCount().values.distinct().size)
            swatches.last().performProductClick().assertIsSelected()
            composeRule.onNodeWithTag("expert.editor.name").performTextReplacement(expertName)
            val save = composeRule.onNodeWithTag("expert.editor.save").assertIsDisplayed()
            val navigation = composeRule.onAllNodesWithTag("navigation.bottom").fetchSemanticsNodes().singleOrNull()
            if (navigation != null) assertTrue(save.fetchSemanticsNode().boundsInRoot.bottom <= navigation.boundsInRoot.top)
            captureScreenshot("android-expert-before-cancel.png")
            composeRule.onNodeWithTag("expert.editor.cancel").assertIsDisplayed().performTouchInput { click() }
            val keepEditing = hasText(context.getString(R.string.scheduled_keep_editing))
            composeRule.waitUntil(10_000) { composeRule.onAllNodes(keepEditing).fetchSemanticsNodes().size == 1 }
            captureScreenshot("android-expert-discard-dialog.png")
            composeRule.onNode(keepEditing).performProductClick()
            composeRule.waitUntil(10_000) { composeRule.onAllNodes(keepEditing).fetchSemanticsNodes().isEmpty() }
            composeRule.onNodeWithTag("expert.editor.name").assert(hasText(expertName))
            swatches.last().assertIsSelected()
            captureScreenshot("android-expert-retained-draft.png")
            save.assert(isEnabled()).assertIsDisplayed().performProductClick()
            try {
                composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag("expert.directory.list").fetchSemanticsNodes().isNotEmpty() }
            } catch (failure: Throwable) {
                captureScreenshot("android-expert-save-failure.png")
                throw failure
            }
            composeRule.onNodeWithText(expertName).assertExists()
            instrumentation.sendKeyDownUpSync(android.view.KeyEvent.KEYCODE_BACK)
        }
        composeRule.onNodeWithText(capabilitiesLabel, useUnmergedTree = true).performProductScrollTo().performProductClick()
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodesWithTag("intelligence.capabilities.skills").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("intelligence.capabilities.skills").assertIsDisplayed().assertIsSelected()
        composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag("intelligence.skills.actions").fetchSemanticsNodes().isNotEmpty() }
        captureScreenshot("android-06-capabilities.png")
        val search = composeRule.onNodeWithTag("intelligence.capabilities.search")
        fun filterSkills(query: String) {
            search.performTextReplacement(query)
            search.performImeAction()
        }
        filterSkills("absent-4f08-feature")
        composeRule.onNodeWithText(context.getString(R.string.intelligence_capability_no_match)).assertIsDisplayed()
        captureScreenshot("android-skills-no-matches.png")
        composeRule.onNodeWithTag("intelligence.capabilities.clear").performProductClick()
        composeRule.onNodeWithTag("intelligence.skills.actions").performProductClick()
        composeRule.onNodeWithTag("intelligence.skills.github.open").assertIsDisplayed()
        captureScreenshot("android-skills-menu.png")
        composeRule.onNodeWithTag("intelligence.capabilities.add").performProductClick()
        val skillName = "review-" + UUID.randomUUID().toString().take(7)
        val instructions = "Review the release notes and list the user-visible changes."
        composeRule.onNodeWithTag("skill.editor.name").performTextReplacement(skillName)
        composeRule.onNodeWithTag("skill.editor.content").performTextReplacement(instructions)
        val saveSkill = composeRule.onNodeWithText(context.getString(R.string.common_save))
        saveSkill.assert(isEnabled()).assertIsDisplayed()
        captureScreenshot("android-skill-editor.png")
        saveSkill.performProductClick()
        composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag("skill.editor.name").fetchSemanticsNodes().isEmpty() }
        filterSkills(skillName.takeLast(6))
        composeRule.waitUntil(10_000) { composeRule.onAllNodesWithText(skillName).fetchSemanticsNodes().isNotEmpty() }
        val filtered = composeRule.onNode(hasText(skillName) and hasClickAction())
        filtered.assertIsDisplayed()
        captureScreenshot("android-skills-filtered.png")
        filtered.performProductClick()
        composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag("skill.editor.content").fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithTag("skill.editor.name").assert(hasText(skillName))
        composeRule.onNodeWithTag("skill.editor.content").assert(hasText(instructions))
        composeRule.onNodeWithText(context.getString(R.string.common_cancel)).performProductClick()
        filterSkills("")
        if (InstrumentationRegistry.getArguments().getString("realLlmGithubSkill") == "true") {
            composeRule.onNodeWithTag("intelligence.skills.actions").performProductClick()
            composeRule.onNodeWithTag("intelligence.skills.github.open").performProductScrollTo().performProductClick()
            val source = composeRule.onNodeWithTag("skill.github.direct.source")
            composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag("skill.github.direct.source").fetchSemanticsNodes().size == 1 }
            val install = composeRule.onNodeWithTag("skill.github.direct.install")
            fun installFrom(url: String) {
                source.performProductScrollTo().performTextReplacement(url)
                composeRule.activityRule.scenario.onActivity { activity ->
                    activity.getSystemService(android.view.inputmethod.InputMethodManager::class.java)
                        .hideSoftInputFromWindow(activity.window.decorView.windowToken, 0)
                }
                install.performProductScrollTo().assertIsDisplayed().performProductClick()
            }
            installFrom("https://github.com/anthropics/skills/blob/main/missing-qa/SKILL.md")
            composeRule.waitUntil(40_000) { composeRule.onAllNodesWithTag("skill.github.error").fetchSemanticsNodes().isNotEmpty() }
            captureScreenshot("android-skill-install-rejected.png")
            installFrom("https://github.com/anthropics/skills/blob/main/skills/frontend-design/SKILL.md")
            composeRule.waitUntil(40_000) { composeRule.onAllNodesWithTag("skill.github.success").fetchSemanticsNodes().isNotEmpty() }
            composeRule.onNodeWithText(context.getString(R.string.common_close)).performProductClick()
            filterSkills("frontend-des")
            composeRule.onNode(hasText("frontend-design") and hasClickAction()).performProductScrollTo().assertIsDisplayed()
            captureScreenshot("android-skill-installed-in-settings.png")
        }
        val mcp = composeRule.onNodeWithTag("intelligence.capabilities.mcp")
        mcp.performProductScrollTo().performTouchInput { click() }
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodes(hasTestTag("intelligence.capabilities.mcp") and isSelected()).fetchSemanticsNodes().isNotEmpty()
        }
        captureScreenshot("android-mcp-empty.png")
        composeRule.onNodeWithTag("intelligence.capabilities.add").performProductScrollTo().performProductClick()
        val name = composeRule.onNodeWithTag("mcp.editor.name")
        val url = composeRule.onNodeWithTag("mcp.editor.endpoint")
        val cancel = composeRule.onNodeWithText(context.getString(R.string.common_cancel))
        name.performTextReplacement("QA temporary endpoint")
        url.performTextReplacement("file:///invalid")
        composeRule.onNodeWithText(context.getString(R.string.chat_mcp_endpoint_invalid)).assertExists()
        composeRule.onNodeWithText(context.getString(R.string.common_save)).assertIsNotEnabled()
        cancel.performProductScrollTo().performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.models_keep_editing)).performProductClick()
        url.assert(hasText("file:///invalid"))
        composeRule.activityRule.scenario.recreate()
        composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag("mcp.editor.endpoint").fetchSemanticsNodes().isNotEmpty() }
        name.assert(hasText("QA temporary endpoint"))
        url.assert(hasText("file:///invalid"))
        cancel.performProductScrollTo().performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.models_discard_changes_action)).performProductClick()
        mcp.assertIsSelected()
        composeRule.onNodeWithTag("intelligence.capabilities.add").performProductScrollTo().performProductClick()
        name.assert(hasText(""))
        url.assert(hasText(""))
        val server = "QA MCP " + UUID.randomUUID().toString().take(8)
        val savedUrl = mcpEndpoint ?: "http://127.0.0.1:1/mcp"
        name.performTextReplacement(server)
        url.performTextReplacement(savedUrl)
        composeRule.onNodeWithText(context.getString(R.string.common_save)).performProductScrollTo().performProductClick()
        composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag("mcp.editor.endpoint").fetchSemanticsNodes().isEmpty() }
        val toggle = composeRule.onNodeWithContentDescription(server)
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodes(hasContentDescription(server)).fetchSemanticsNodes().isNotEmpty()
        }
        toggle.assertIsOn()
        if (mcpEndpoint != null) {
            val app = EntryPointAccessors.fromApplication(context.applicationContext, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
            val serverId = app.listMcpServers().single { it.name == server }.serverId
            val allowed = JsonArray(listOf(JsonPrimitive(serverId)))
            val catalog = app.mobileMcpHost(buildJsonObject {
                put("type", "prepare")
                put("allowed_server_ids", allowed)
            })
            val tool = catalog.getValue("tools").jsonArray.map { it.jsonObject }
                .single { it["tool_name"]?.jsonPrimitive?.content == "reverse_text" }
            val capability = tool.getValue("function").jsonObject.getValue("name").jsonPrimitive.content
            val challenge = UUID.randomUUID().toString()
            val callId = UUID.randomUUID().toString()
            fun invoke(id: String, input: JsonObject) = app.mobileMcpHost(buildJsonObject {
                put("type", "execute")
                put("allowed_server_ids", allowed)
                put("request", buildJsonObject {
                    put("payload", buildJsonObject {
                        put("call_id", id)
                        put("capability_id", capability)
                        put("input", input)
                    })
                })
            })
            val result = invoke(callId, buildJsonObject { put("text", challenge) })
            assertEquals(callId, result.getValue("call_id").jsonPrimitive.content)
            assertEquals("succeeded", result.getValue("outcome").jsonPrimitive.content)
            val content = result.getValue("output").jsonObject.getValue("result").jsonObject.getValue("content").jsonArray
            assertEquals(challenge.reversed(), content.single().jsonObject.getValue("text").jsonPrimitive.content)
            val rejected = invoke(UUID.randomUUID().toString(), buildJsonObject {})
            assertEquals("failed", rejected.getValue("outcome").jsonPrimitive.content)
            assertEquals("true", rejected.getValue("output").jsonObject.getValue("result").jsonObject
                .getValue("isError").jsonPrimitive.content)
            captureScreenshot("android-mcp-connected.png")
        }
        toggle.performProductClick()
        composeRule.waitUntil(10_000) {
            toggle.fetchSemanticsNode().config.getOrNull(SemanticsProperties.ToggleableState) ==
                androidx.compose.ui.state.ToggleableState.Off
        }
        composeRule.onNodeWithTag("intelligence.capabilities.skills").performProductClick()
        mcp.performProductScrollTo().performTouchInput { click() }
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodes(hasTestTag("intelligence.capabilities.mcp") and isSelected()).fetchSemanticsNodes().isNotEmpty()
        }
        toggle.assertIsOff()
        val tile = composeRule.onNodeWithText(server)
        tile.performProductScrollTo().performProductClick()
        name.assert(hasText(server))
        url.assert(hasText(savedUrl))
        // Change the same endpoint through Core while its editor holds an unsaved draft.
        val runtime = EntryPointAccessors.fromApplication(context.applicationContext, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
        val original = runtime.mcpEditorSnapshots().single { it.server.name == server }
        val externalUrl = "https://example.org/changed"
        val staleDraft = "https://example.org/unsaved"
        url.performTextReplacement(staleDraft)
        runtime.configureMcpServer(original, original.server.copy(url = externalUrl))
        composeRule.onNodeWithText(context.getString(R.string.common_save)).performProductScrollTo().performProductClick()
        try {
            composeRule.waitUntil(15_000) { composeRule.onAllNodesWithText(context.getString(R.string.ui_edit_review_version)).fetchSemanticsNodes().isNotEmpty() }
        } catch (failure: Throwable) {
            captureScreenshot("android-mcp-conflict-failure.png")
            throw failure
        }
        url.assert(hasText(staleDraft))
        composeRule.onNodeWithText(context.getString(R.string.common_save)).assertIsNotEnabled()
        captureScreenshot("android-mcp-concurrent-edit.png")
        cancel.performProductScrollTo().performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.models_discard_changes_action)).performProductClick()
        tile.performProductScrollTo().performProductClick()
        url.assert(hasText(externalUrl))
        cancel.performProductScrollTo().performProductClick()
        val menu = hasContentDescription(context.getString(R.string.intelligence_more)) and
            hasAnyAncestor(hasTestTag("intelligence.capabilities.row.MCP.${original.server.serverId}"))
        composeRule.onNode(menu).performProductClick()
        val delete = hasText(context.getString(R.string.common_delete)) and hasClickAction()
        composeRule.onNode(delete).performProductClick()
        composeRule.onNode(delete).performProductClick()
        composeRule.waitUntil(10_000) { composeRule.onAllNodesWithText(server).fetchSemanticsNodes().isEmpty() }
        composeRule.onNodeWithTag("intelligence.capabilities.plugins").performProductClick().assertIsSelected()
        composeRule.onNodeWithTag("intelligence.harness.plugins").assertIsDisplayed()
        captureScreenshot("android-07-plugins.png")
        if (InstrumentationRegistry.getArguments().getString("realLlmGithubSkill") == "true") {
            composeRule.onNodeWithTag("intelligence.harness.plugins").performProductClick()
            composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag("models.host.heading").fetchSemanticsNodes().isNotEmpty() }
            captureScreenshot("android-skill-plugin-host-boundary.png")
        }
    }

    @Test
    fun directApprovalScope() {
        val port = InstrumentationRegistry.getArguments().getString("dataToolFixturePort")?.toIntOrNull()
        assumeTrue("Requires the isolated mobile E2E model endpoint", port != null)
        requireIsolatedProductTestUser(context)
        val app = context.applicationContext
        val runtime = EntryPointAccessors.fromApplication(app, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
        val secure = SecureTokenStore(app)
        val preferences = PreferenceDataStore(app, secure)
        val store = MemoryProfileDataStore(app, secure, runtime)
        runBlocking {
            preferences.setOnboardingCompleted()
            preferences.setAgentModeEnabled(true)
            configureRealLanModel(runtime, secure, store, preferences,
                RealModelFixture("http://127.0.0.1:$port/v1", "e2e-vision-pro", "isolated", "chat_completions"))
        }
        waitForWorkspaceReady()
        selectTab(R.string.tab_chat)
        composeRule.waitUntil(12_000) { composeRule.onAllNodesWithTag("chat.conversations.new").fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithTag("chat.conversations.new").performProductClick()
        composeRule.waitUntil(12_000) { composeRule.onAllNodesWithTag("chat.topbar.more").fetchSemanticsNodes().isNotEmpty() }
        val picker = "chat.composer.toolsets"
        composeRule.onNodeWithTag("chat.composer.permissionMode").performProductClick()
        composeRule.waitUntil(25_000) { composeRule.onAllNodes(hasTestTag(picker) and isEnabled()).fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithTag(picker).performProductClick()
        composeRule.onNodeWithTag("chat.toolsets.inherit").assertExists()
        captureScreenshot("android-toolsets.png")
        val preset = context.getString(R.string.custom_tools_preset_preset_research_web_name)
        composeRule.onNodeWithText(preset).performProductClick()
        composeRule.waitUntil(12_000) { composeRule.onAllNodes(hasTestTag(picker) and hasText(preset) and isEnabled()).fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithTag("chat.toolsets.inherit").performProductClick()
        composeRule.waitUntil(12_000) { composeRule.onAllNodes(hasTestTag(picker) and hasText(context.getString(R.string.toolset_ui_default_set)) and isEnabled()).fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithTag(picker).performProductClick()
        composeRule.onNodeWithTag("chat.permissionMode.cautious").performProductClick()
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodes(hasTestTag("chat.composer.permissionMode") and isEnabled() and
                hasContentDescription(com.nola.ui.components.PermissionStrings(context).mode(AndroidAgentPermissionMode.Cautious), substring = true)).fetchSemanticsNodes().isNotEmpty()
        }
        val prior = runtime.listConversations().map { it.id }.toSet()
        val file = File(runtime.databaseFile.parentFile, "review.txt")
        check(file.createNewFile())
        try {
            file.writeText("old")
            composeRule.onNodeWithTag("chat.composer.input").performProductInput("[E2E_DIRECT_APPROVAL]")
            composeRule.onNode(hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()).performProductClick()
            val approve = hasText(context.getString(R.string.permission_action_allow_conversation)) and isEnabled()
            composeRule.waitUntil(25_000) { composeRule.onAllNodes(approve).fetchSemanticsNodes().isNotEmpty() }
            assertEquals("old", file.readText())
            val owner = runtime.listConversations().single { it.id !in prior }.id
            assertEquals(AndroidAgentPermissionMode.Cautious, runtime.conversationPermissionMode(owner))
            val settings = Json.parseToJsonElement(requireNotNull(runtime.loadConversationSettingsJson(owner))).jsonObject
            assertEquals(JsonPrimitive("cautious"), settings["permissionModeRawValue"])
            composeRule.waitUntil(5_000) {
                composeRule.onAllNodesWithTag("chat.tool.activity").fetchSemanticsNodes().size +
                    composeRule.onAllNodesWithTag("chat.reply.activity").fetchSemanticsNodes().size == 1 &&
                    composeRule.onAllNodesWithText(context.getString(R.string.chat_thinking)).fetchSemanticsNodes().isEmpty()
            }
            captureScreenshot("android-direct-approval.png")
            composeRule.onNode(approve).performProductClick()
            awaitRealReply("SOURCE_reviewed")
            assertEquals("new", file.readText())
            assertEquals(AndroidAgentPermissionMode.Cautious, runtime.conversationPermissionMode(owner))
            val summary = hasTestTag("chat.tool.activity")
            composeRule.waitUntil(15_000) { composeRule.onAllNodes(summary).fetchSemanticsNodes().size == 1 }
            composeRule.onNode(summary).assertIsDisplayed()
            composeRule.onNodeWithTag("chat.reply.activity").assertDoesNotExist()
            composeRule.onNodeWithText(context.getString(R.string.chat_thinking)).assertDoesNotExist()
            captureScreenshot("android-tool-activity.png")
            composeRule.onNode(summary).performProductClick()
            if (InstrumentationRegistry.getArguments().getString("testToolCancellation") == "true") {
                composeRule.onNodeWithText("已写入 ", substring = true).assertIsDisplayed()
                composeRule.onNodeWithText("Wrote ", substring = true).assertDoesNotExist()
                val started = context.getString(R.string.canonical_started)
                val technical = composeRule.onNodeWithTag("chat.tool.technical")
                technical.assertIsDisplayed()
                composeRule.onNodeWithText(started).assertDoesNotExist()
                captureScreenshot("android-tool-result.png")
                technical.performProductClick()
                composeRule.onNodeWithText(started).assertExists()
                technical.performProductClick()
                composeRule.waitUntil(10_000) { composeRule.onAllNodesWithText(started).fetchSemanticsNodes().isEmpty() }
            }
            val parameters = context.getString(R.string.chat_host_tool_parameters)
            composeRule.onNodeWithText(parameters).assertIsDisplayed().performProductClick()
            composeRule.onNodeWithTag("chat.tool.call").assertDoesNotExist()
            assertTrue(composeRule.onAllNodesWithText("expected_sha256", substring = true).fetchSemanticsNodes().isNotEmpty())
            captureScreenshot("android-tool-parameters.png")
            composeRule.onNode(summary).performProductClick()
            composeRule.waitUntil(10_000) { composeRule.onAllNodesWithText(parameters).fetchSemanticsNodes().isEmpty() }
            composeRule.onNode(summary).performProductClick()
            composeRule.onNodeWithText(parameters).assertIsDisplayed()
            if (InstrumentationRegistry.getArguments().getString("testToolCancellation") == "true") {
                verifyCancellationDuringApproval(runtime, file, owner)
            }
        } catch (failure: Throwable) {
            runCatching { captureScreenshot("android-tool-failure.png") }
            throw failure
        } finally {
            file.delete()
        }
    }

    private fun verifyCancellationDuringApproval(runtime: AndroidApplicationRuntime, file: File, completedOwner: String) {
        // A grant belongs to its original conversation only. Stopping the next one
        // while approval is pending must not change the file or recolor prior history.
        val prior = runtime.listConversations().map { it.id }.toSet()
        composeRule.onNodeWithTag("chat.conversation.back").performProductClick()
        composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag("chat.conversations.new").fetchSemanticsNodes().size == 1 }
        composeRule.onNodeWithTag("chat.conversations.new").performProductClick()
        val cautious = hasTestTag("chat.composer.permissionMode") and isEnabled() and
            hasContentDescription(com.nola.ui.components.PermissionStrings(context).mode(AndroidAgentPermissionMode.Cautious), substring = true)
        val editor = hasTestTag("chat.composer.input") and isEnabled()
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodes(cautious).fetchSemanticsNodes().size == 1 &&
                composeRule.onAllNodes(editor).fetchSemanticsNodes().size == 1
        }
        file.writeText("old")
        composeRule.onNode(editor).performProductInput("[E2E_DIRECT_APPROVAL]")
        composeRule.onNode(hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()).performProductClick()
        val approve = hasText(context.getString(R.string.permission_action_allow_conversation)) and isEnabled()
        composeRule.waitUntil(30_000) { composeRule.onAllNodes(approve).fetchSemanticsNodes().size == 1 }
        val owner = runtime.listConversations().single { it.id !in prior }.id
        val stop = hasContentDescription(context.getString(R.string.chat_stop)) and isEnabled()
        composeRule.onNode(stop).performProductClick()
        fun calls(id: String) = runtime.loadConversationProjectionV1(id).messages.flatMap { it.parts }
            .filterIsInstance<ConversationProjectionV1.Part.Tool>()
        composeRule.waitUntil(30_000) {
            composeRule.onAllNodes(approve or stop).fetchSemanticsNodes().isEmpty() &&
                calls(owner).singleOrNull()?.state == ConversationProjectionV1.ActivityState.Cancelled
        }
        val snapshot = runtime.conversationRuntimeSnapshot(owner)
        assertTrue(snapshot.pendingInteractions.isEmpty())
        assertTrue(snapshot.liveTurn?.toolCalls.orEmpty().none { it.status == "running" })
        val saved = calls(completedOwner).single()
        assertEquals(ConversationProjectionV1.ActivityState.Completed, saved.state)
        assertEquals("editing", saved.executionStage)
        assertTrue(saved.summary.orEmpty().startsWith("Wrote "))
        assertEquals("old", file.readText())
        val cancelled = hasTestTag("chat.tool.activity") and hasText(context.getString(R.string.canonical_cancelled))
        composeRule.waitUntil(15_000) { composeRule.onAllNodes(cancelled).fetchSemanticsNodes().size == 1 }
        val cancelledReply = runtime.loadConversationProjectionV1(owner).messages.single {
            it.parts.any { part -> part is ConversationProjectionV1.Part.Tool }
        }
        if (cancelledReply.parts.filterIsInstance<ConversationProjectionV1.Part.Text>().all { it.disclosedMarkdown.isBlank() }) {
            for (action in listOf("raw", "quote", "more")) {
                composeRule.onNodeWithTag("chat.message.$action.${cancelledReply.messageId}").assertDoesNotExist()
            }
        }
        captureScreenshot("android-tool-cancelled.png")
        verifyQueueAfterStopAndSteer(runtime, owner, file)
    }

    private fun verifyQueueAfterStopAndSteer(runtime: AndroidApplicationRuntime, owner: String, file: File) {
        val editor = hasTestTag("chat.composer.input") and isEnabled()
        val approve = hasText(context.getString(R.string.permission_action_allow_conversation)) and isEnabled()
        val send = hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()
        val stop = hasContentDescription(context.getString(R.string.chat_stop)) and isEnabled()
        val queueButton = hasContentDescription(context.getString(R.string.chat_queue_send))
        val queue = queueButton and isEnabled()
        fun startApproval() {
            composeRule.waitUntil(15_000) { composeRule.onAllNodes(editor).fetchSemanticsNodes().size == 1 }
            composeRule.onNode(editor).performTextReplacement("[E2E_DIRECT_APPROVAL]")
            composeRule.waitUntil(10_000) { composeRule.onAllNodes(send).fetchSemanticsNodes().size == 1 }
            composeRule.onNode(send).performProductClick()
            composeRule.waitUntil(25_000) { composeRule.onAllNodes(approve).fetchSemanticsNodes().size == 1 }
        }
        fun enqueue(message: String): String {
            composeRule.onNode(editor).performTextReplacement(message)
            composeRule.waitUntil(10_000) { composeRule.onAllNodes(queue).fetchSemanticsNodes().size == 1 }
            composeRule.onNode(queue).assertIsDisplayed().performProductClick()
            try {
                composeRule.waitUntil(20_000) {
                    check(composeRule.onAllNodesWithText(context.getString(R.string.chat_queue_error)).fetchSemanticsNodes().isEmpty()) {
                        "Core rejected enqueue"
                    }
                    composeRule.onAllNodes(queueButton).fetchSemanticsNodes().isEmpty() &&
                        runtime.conversationRuntimeSnapshot(owner).queuedMessages.any { it.content == message }
                }
            } catch (timeout: androidx.compose.ui.test.ComposeTimeoutException) {
                val accepted = runtime.conversationRuntimeSnapshot(owner).queuedMessages.any { it.content == message }
                throw AssertionError("Enqueue did not settle (accepted=$accepted)", timeout)
            }
            return runtime.conversationRuntimeSnapshot(owner).queuedMessages.single { it.content == message }.id
        }
        val list = composeRule.onNodeWithTag("chat.queue.list")
        fun remove(id: String) {
            val button = hasTestTag("chat.queue.remove.$id")
            list.performScrollToNode(button)
            composeRule.onNode(button).performProductClick()
            composeRule.waitUntil(10_000) {
                runtime.conversationRuntimeSnapshot(owner).queuedMessages.none { it.id == id } &&
                    composeRule.onAllNodes(button).fetchSemanticsNodes().isEmpty()
            }
        }

        val paused = "暂停后保留"
        val priority = "先处理这条"
        val draft = "草稿仍在"
        fun submitNow(command: String) {
            composeRule.onNode(editor).performTextReplacement(command)
            composeRule.waitUntil(10_000) { composeRule.onAllNodes(send).fetchSemanticsNodes().size == 1 }
            composeRule.onNode(send).performProductClick()
        }
        startApproval()
        val active = checkNotNull(runtime.conversationRuntimeSnapshot(owner).activeRunId)
        submitNow("/now")
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodesWithText(context.getString(R.string.chat_queue_empty)).fetchSemanticsNodes().size == 1
        }
        assertEquals(active, runtime.conversationRuntimeSnapshot(owner).activeRunId)
        composeRule.onNode(approve).assertExists()
        val first = enqueue(paused)
        val second = enqueue(priority)
        val third = enqueue("检查第三条")
        val fourth = enqueue("检查第四条")
        composeRule.onNode(editor).performTextReplacement(draft)
        list.performScrollToIndex(0)
        composeRule.onNodeWithTag("chat.queue.steer.$first").assert(hasText(context.getString(R.string.chat_queue_interrupt_send)))
        captureScreenshot("android-queue-running.png")
        list.performScrollToNode(hasTestTag("chat.queue.remove.$fourth"))
        composeRule.onNodeWithTag("chat.queue.remove.$fourth").assertIsDisplayed()
        composeRule.onNode(stop).assertIsDisplayed().performProductClick()
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodes(approve or stop).fetchSemanticsNodes().isEmpty() &&
                runtime.conversationRuntimeSnapshot(owner).activeRunId == null
        }
        composeRule.onNode(editor).assert(hasText(draft))
        assertEquals(listOf(first, second, third, fourth), runtime.conversationRuntimeSnapshot(owner).queuedMessages.map { it.id })
        list.performScrollToIndex(0)
        val idleLabel = hasTestTag("chat.queue.steer.$first") and hasText(context.getString(R.string.chat_queue_steer_now))
        composeRule.waitUntil(10_000) { composeRule.onAllNodes(idleLabel).fetchSemanticsNodes().size == 1 }
        captureScreenshot("android-queue-paused.png")
        remove(fourth)
        remove(third)

        // Explicitly interrupt a new approval. The other item was queued on
        // the previous stopped turn, so it must not follow this one.
        startApproval()
        composeRule.onNode(editor).performTextReplacement(draft)
        list.performScrollToNode(hasTestTag("chat.queue.steer.$second"))
        composeRule.onNodeWithTag("chat.queue.steer.$second").performProductClick()
        awaitRealReply("ECHO_OK:$priority")
        assertEquals(listOf(first), runtime.conversationRuntimeSnapshot(owner).queuedMessages.map { it.id })
        assertEquals("old", file.readText())
        composeRule.onNode(editor).assert(hasText(draft))
        submitNow("/now")
        awaitRealReply("ECHO_OK:$paused")
        assertTrue(runtime.conversationRuntimeSnapshot(owner).queuedMessages.isEmpty())
        val immediate = "空闲时直接发送"
        submitNow("/now $immediate")
        awaitRealReply("ECHO_OK:$immediate")

        // Two fresh messages should advance in order only on a successful seal.
        val later = "按顺序发送第一条"
        val last = "按顺序发送第二条"
        startApproval()
        enqueue(later)
        enqueue(last)
        composeRule.onNode(editor).performTextReplacement(draft)
        // Long paste uses the product import path. Neither queue nor /now may
        // silently omit the file or consume this newer draft after admission.
        composeRule.onNode(editor).performTextReplacement(draft + "Nola attachment text ".repeat(140))
        val attachment = hasText("pasted-text-1.txt", substring = true)
        composeRule.waitUntil(20_000) { composeRule.onAllNodes(attachment).fetchSemanticsNodes().size == 1 }
        composeRule.onNodeWithTag("chat.queue.textOnly").assertIsDisplayed()
        composeRule.onNode(queueButton).assertDoesNotExist()
        composeRule.onNode(editor).performTextReplacement("/now $draft")
        composeRule.onNode(send).assertDoesNotExist()
        composeRule.onNodeWithTag("chat.queue.textOnly").assertIsDisplayed()
        composeRule.onNode(editor).performTextReplacement(draft)
        captureScreenshot("android-queue-text-only.png")
        composeRule.onNodeWithTag("chat-transcript-list").performScrollToNode(approve)
        composeRule.onNode(approve).performProductScrollTo().performProductClick()
        awaitRealReply("ECHO_OK:$last")
        val sent = runtime.loadConversationProjectionV1(owner).messages
            .filter { it.role == ConversationProjectionV1.Role.User }
            .flatMap { it.parts.filterIsInstance<ConversationProjectionV1.Part.Text>() }
            .map { it.disclosedMarkdown }
            .filter { it in setOf(paused, priority, immediate, later, last) }
        assertEquals(listOf(priority, paused, immediate, later, last), sent)
        assertTrue(runtime.conversationRuntimeSnapshot(owner).queuedMessages.isEmpty())
        composeRule.onNode(editor).assert(hasText(draft))
        composeRule.onNode(attachment).assertIsDisplayed()
        composeRule.onNodeWithTag("chat.queue.textOnly").assertDoesNotExist()
        assertEquals("new", file.readText())
    }

    @Test
    fun conversationDataTools() {
        val args = InstrumentationRegistry.getArguments()
        val port = args.getString("dataToolFixturePort")?.toIntOrNull()
        assumeTrue("Requires an isolated AVD with seeded Contacts, calendar and reminder providers", port != null)
        requireIsolatedProductTestUser(context)
        val app = context.applicationContext
        val runtime = EntryPointAccessors.fromApplication(app, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
        val secure = SecureTokenStore(app)
        val preferences = PreferenceDataStore(app, secure)
        val store = MemoryProfileDataStore(app, secure, runtime)
        val id = "81a97a1d-5267-4b34-914a-9815df9e0262"
        runBlocking {
            preferences.setOnboardingCompleted()
            preferences.setAgentModeEnabled(true)
            configureRealLanModel(runtime, secure, store, preferences,
                RealModelFixture("http://127.0.0.1:$port/v1", "e2e-vision-pro", "isolated", "chat_completions"))
            if (runtime.listDataSources(emptySet()).none { it.id == id }) runtime.saveDataSource(com.nola.domain.model.CustomDataSourceConfig(
                id = id, name = "FixtureFeed", location = "https://example.invalid/fixture",
                cachedContent = "NolaFixture FixturePayload", lastSuccessfulReadAt = System.currentTimeMillis(),
                validationContract = com.nola.domain.model.DataSourceValidationContract(
                    sourceId = id, readerDescription = "Fixture text", format = "text", schemaFields = listOf("text"),
                    recordCount = 1, redactedSample = "<redacted>",
                    readRecipe = com.nola.domain.model.DataSourceReadRecipe(
                        com.nola.domain.model.DataSourceReadMethod.HttpGet, "android.http.get", listOf("url"), """{"type":"object"}"""
                    )
                )
            ))
        }
        waitForWorkspaceReady()
        selectTab(R.string.tab_chat)
        composeRule.waitUntil(12_000) { composeRule.onAllNodesWithTag("chat.conversations.new").fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithTag("chat.conversations.new").performProductClick()
        composeRule.waitUntil(12_000) { composeRule.onAllNodesWithTag("chat.topbar.more").fetchSemanticsNodes().isNotEmpty() }
        val includeHealth = args.getString("seededHealthConnect") == "true"
        val keys = listOfNotNull("data_source:$id", "health:android".takeIf { includeHealth }, "system:contacts", "system:calendars", "system:reminders")
        fun setSources(enabled: Boolean) {
            openConversationAccessMenu()
            for (key in keys) {
                val tag = "chat.access.source.$key"
                composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }
                val node = composeRule.onNodeWithTag(tag)
                node.performProductScrollTo().performProductClick()
                val expected = if (enabled) androidx.compose.ui.test.isOn() else androidx.compose.ui.test.isOff()
                composeRule.waitUntil(8_000) { composeRule.onAllNodes(hasTestTag(tag) and expected).fetchSemanticsNodes().size == 1 }
            }
            if (enabled) {
                composeRule.onNodeWithText(context.getString(R.string.chat_calendar_reminders)).assertIsDisplayed()
                captureScreenshot("android-source-tools.png")
            }
            instrumentation.sendKeyDownUpSync(android.view.KeyEvent.KEYCODE_BACK)
            composeRule.waitUntil(5_000) { composeRule.onAllNodesWithTag("chat.access.web").fetchSemanticsNodes().isEmpty() }
        }
        fun send(prompt: String, marker: String) {
            composeRule.onNodeWithTag("chat.composer.input").performProductInput(prompt)
            composeRule.onNode(hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()).performProductClick()
            awaitRealReply(marker)
        }
        setSources(true)
        if (args.getString("sourceScreenshotOnly") == "true") return
        send(if (includeHealth) "[E2E_ANDROID_HEALTH]" else "[E2E_ANDROID_READ]", "SOURCE_android")
        setSources(false)
        send("[E2E_SOURCE_OFF]", "SOURCE_off")
    }

    /** Real worker publication → Host API → Compose task card → scoped cancellation. */
    @Test
    fun assignedBotOnPairedDevice() {
        val args = InstrumentationRegistry.getArguments()
        val id = args.getString("assignedRun")
        assumeTrue("Requires real_bot_delegation_e2e.py --android-avd", !id.isNullOrBlank())
        requireIsolatedProductTestUser(context)
        val origin = requireNotNull(args.getString("testHostUrl"))
        require(origin.matches(Regex("""http://127\.0\.0\.1:[0-9]{1,5}""")))
        val owner = "external_mcp_bridge"
        val token = File(context.filesDir, "nola-host-e2e-token").let { file ->
            try { file.readText().trim() } finally { file.delete() }
        }
        val client = com.nola.di.NetworkModule.provideKtorClient()
        try {
            val api = com.nola.data.remote.api.WebHostApiService(
                client, com.nola.di.NetworkModule.provideSseClient(client),
                com.nola.data.remote.api.WebHostHttpClientFactory(client),
            )
            fun fetch() = runBlocking {
                api.verifyRuns(origin, token, "", owner).single { it.run.id == id }
            }
            val initial = fetch()
            assertTrue(initial.run.snapshotOid.isBlank())
            val job = initial.jobs.single { it.epoch == initial.run.epoch }
            assertEquals("node_bot", job.assignment?.kind)
            assertEquals("review-device", job.assignment?.targetNodeId)
            assertEquals("Analyst", job.assignment?.displayName)
            assertTrue(job.claimedByNodeId == null && job.status == "queued")
            var dark by mutableStateOf(false)
            var current by mutableStateOf(initial)
            var cancelRequested = false
            composeRule.activityRule.scenario.onActivity { activity ->
                activity.setContent {
                    NolaTheme(darkTheme = dark) {
                        androidx.compose.material3.Surface(Modifier.fillMaxSize()) {
                            Column(Modifier.statusBarsPadding().padding(16.dp)) {
                                com.nola.ui.screen.chat.VerifyRunCard(current, fresh = true, canDecide = true) { run, decision ->
                                    check(decision == null && run == initial.run)
                                    cancelRequested = true
                                }
                            }
                        }
                    }
                }
            }
            for (scheme in listOf("light", "dark")) {
                composeRule.runOnIdle { dark = scheme == "dark" }
                composeRule.onNodeWithText("Analyst", substring = true).assertIsDisplayed()
                composeRule.onNodeWithText("review-device", substring = true).assertIsDisplayed()
                val repeated = " · " + context.getString(R.string.chat_task_status_queued)
                composeRule.onNodeWithText(repeated, substring = true).assertDoesNotExist()
                composeRule.onNodeWithTag("worker.task.approve").assertDoesNotExist()
                captureScreenshot("android-assigned-bot-$scheme.png")
            }
            composeRule.onNodeWithTag("worker.task.cancelRun").performProductClick()
            composeRule.runOnIdle { assertTrue(cancelRequested) }
            runBlocking { api.cancelVerifyRun(origin, token, "", owner, initial.run) }
            val cancelled = fetch()
            assertEquals("CANCELLED", cancelled.run.phase)
            composeRule.runOnIdle { current = cancelled }
            composeRule.onNodeWithTag("worker.task.cancelRun").assertDoesNotExist()
            composeRule.onNodeWithText("Analyst", substring = true).assertIsDisplayed()
        } finally {
            client.close()
        }
    }

    /** Explicit selection, persistence and both JNI request paths on an owned AVD only. */
    @Test
    fun chatGptAccountSelectionReopensWithoutAnApiKey() {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Requires a disposable AVD", !args.getString("isolatedAvdRunId").isNullOrBlank())
        requireIsolatedProductTestUser(context)
        val app = context.applicationContext
        val runtime = EntryPointAccessors.fromApplication(app, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
        val prefs = EntryPointAccessors.fromApplication(app,
            com.nola.ui.screen.chat.ChatArtifactHostEntryPoint::class.java).preferenceDataStore()
        waitForWorkspaceReady()
        check(runtime.chatgptPlanStatus().state == "signed_out")
        for (name in listOf("vault.chatgpt-plan.json.key", "vault.chatgpt-plan.json")) {
            val staged = File(context.filesDir, "$name.b64")
            val bytes = android.util.Base64.decode(staged.readText(), android.util.Base64.DEFAULT)
            val file = File(runtime.databaseFile.parentFile, name)
            check(file.createNewFile())
            file.writeBytes(bytes)
        }
        val status = runtime.chatgptPlanStatus()
        check(status.state == "connected" && status.account == "Expired mobile session")
        val item = status.models.single()
        check(item.name == "GPT-4.1 mini" && runtime.modelProfile(item.id) == null)
        selectTab(R.string.tab_connections)
        composeRule.waitUntil(12_000) { composeRule.onAllNodesWithTag("connections.section.0").fetchSemanticsNodes().size == 1 }
        composeRule.onNodeWithTag("connections.section.0").performProductClick()
        composeRule.waitUntil(12_000) { composeRule.onAllNodesWithText(item.name).fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithText(item.name).performProductScrollTo().assertIsDisplayed().performProductClick()
        composeRule.waitUntil(12_000) {
            val selected = runtime.modelProfile(item.id)?.toConfiguredModelInfo() ?: return@waitUntil false
            runBlocking { com.nola.data.local.AppDefaultModel(prefs, runtime).current(listOf(selected)) }?.id == item.id
        }
        composeRule.waitUntil(12_000) {
            composeRule.onAllNodes(hasText(item.name) and isSelected()).fetchSemanticsNodes().size == 1
        }
        composeRule.onNodeWithText(item.name).assertIsSelected()
        composeRule.onNodeWithTag("models.row.menu." + item.id).assertIsDisplayed()
        composeRule.waitForIdle()
        captureScreenshot("android-chatgpt-selected.png")

        val store = MemoryProfileDataStore(app, SecureTokenStore(app), runtime)
        val repository = com.nola.data.repository.ModelRepositoryImpl(store, com.nola.llm.local.DeviceModelStore(app))
        val model = checkNotNull(runBlocking { com.nola.data.local.AppDefaultModel(prefs, runtime).current(repository.listConfiguredModels()) })
        val config = checkNotNull(runBlocking { repository.getApiModelConfigFor(model) })
        assertTrue(config.apiKey.isEmpty())
        assertEquals(item.id, config.model)
        assertEquals("siwc_responses", config.chatGptPlan?.protocol)
        val snapshot = com.nola.core.cloudTurnModelSnapshot(model, com.nola.domain.model.ModelParameters(),
            config, com.nola.llm.provider.OpenAiProvider(runtime))
        val route = com.nola.core.AndroidCoreAgentTurnRunner.buildRouteJson(snapshot, true)
        assertFalse(route.containsKey("api_key"))
        assertEquals(item.id, route.getValue("model").jsonPrimitive.content)
        val expired = context.getString(R.string.models_chatgpt_expired)
        val startError = runCatching {
            runtime.startAgentTurn(buildJsonObject {
                put("conversation_id", UUID.randomUUID().toString())
                put("run_id", UUID.randomUUID().toString())
                put("prompt", "E2E")
                put("route", route)
            }).close()
        }.exceptionOrNull()
        assertEquals(expired, startError?.message)
        val streamError = runCatching { runBlocking { snapshot.client.chat("E2E", null, false, null) } }.exceptionOrNull()
        assertEquals(expired, streamError?.message)
        assertEquals("signed_out", runtime.chatgptPlanAction("disconnect").state)
        val unavailable = runCatching { runBlocking { repository.getApiModelConfigFor(model) } }.exceptionOrNull()
        assertEquals(context.getString(R.string.models_chatgpt_unavailable), unavailable?.message)
        assertNotNull(runtime.modelProfile(item.id))
    }

    /** Exercise JNI, the actual loopback listener and the account card without a user account. */
    @Test
    fun chatGptSignInLoopbackAndCancellation() {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Requires a disposable AVD", !args.getString("isolatedAvdRunId").isNullOrBlank())
        requireIsolatedProductTestUser(context)
        val runtime = EntryPointAccessors.fromApplication(
            context.applicationContext, HistoricalPartRuntimeEntryPoint::class.java,
        ).applicationRuntime()
        waitForWorkspaceReady()
        check(runtime.chatgptPlanStatus().state == "signed_out")
        val first = runtime.chatgptPlanAction("start")
        assertEquals("signed_out", runtime.chatgptPlanAction("cancel", first.attemptId).state)
        val current = runtime.chatgptPlanAction("start")
        check(current.attemptId != first.attemptId)
        assertEquals("pending", runtime.chatgptPlanAction("cancel", first.attemptId).state)
        val auth = android.net.Uri.parse(checkNotNull(current.authorizationUrl))
        assertEquals("https", auth.scheme)
        assertEquals("auth.openai.com", auth.host)
        assertEquals("S256", auth.getQueryParameter("code_challenge_method"))
        val redirect = android.net.Uri.parse(checkNotNull(auth.getQueryParameter("redirect_uri")))
        assertEquals("127.0.0.1", redirect.host)
        assertEquals("Nola", auth.getQueryParameter("agent_name_hint"))
        assertEquals("/auth/callback", redirect.path)
        val state = checkNotNull(auth.getQueryParameter("state"))
        selectTab(R.string.tab_connections)
        composeRule.waitUntil(12_000) { composeRule.onAllNodesWithTag("connections.section.0").fetchSemanticsNodes().size == 1 }
        composeRule.onNodeWithTag("connections.section.0").performProductClick()
        fun awaitLabel(resource: Int) {
            val text = context.getString(resource)
            composeRule.waitUntil(12_000) { composeRule.onAllNodesWithText(text).fetchSemanticsNodes().isNotEmpty() }
            composeRule.onNodeWithText(text).performProductScrollTo().assertIsDisplayed()
        }
        awaitLabel(R.string.models_chatgpt_pending)
        for (valid in listOf(false, true)) {
            val callback = redirect.buildUpon().appendQueryParameter("error", "access_denied")
                .appendQueryParameter("state", if (valid) state else "stale").build()
            val request = java.net.URL(callback.toString()).openConnection() as java.net.HttpURLConnection
            try {
                request.connectTimeout = 5000
                request.readTimeout = 5000
                request.instanceFollowRedirects = false
                assertEquals(if (valid) 200 else 400, request.responseCode)
                assertEquals("close", request.getHeaderField("Connection"))
                if (!valid) assertEquals("pending", runtime.chatgptPlanStatus().state)
            } finally {
                request.disconnect()
            }
        }
        awaitLabel(R.string.models_chatgpt_incomplete)
        assertEquals("signed_out", runtime.chatgptPlanStatus().state)
        composeRule.onAllNodesWithText("authorization_declined").assertCountEquals(0)
        captureScreenshot("android-chatgpt-declined.png")
    }

    /** Real navigation and Core storage, with a fresh owned emulator and no external provider calls. */
    @Test
    fun connectionProviderEditorFromNavigation() {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Requires a disposable AVD", !args.getString("isolatedAvdRunId").isNullOrBlank())
        require(args.getString("isolatedUserId") == "0")
        requireIsolatedProductTestUser(context)
        val app = context.applicationContext
        val runtime = EntryPointAccessors.fromApplication(app, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
        val store = MemoryProfileDataStore(app, SecureTokenStore(app), runtime)
        val prefs = EntryPointAccessors.fromApplication(app,
            com.nola.ui.screen.chat.ChatArtifactHostEntryPoint::class.java).preferenceDataStore()
        check(store.configuredApiModelProfiles().isEmpty() && runBlocking { prefs.listSavedWebHosts().isEmpty() }) {
            "Use a fresh isolated AVD without any accounts"
        }
        fun node(tag: String): SemanticsNodeInteraction {
            composeRule.waitUntil(12_000) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().size == 1 }
            return composeRule.onNodeWithTag(tag)
        }
        fun fill(endpoint: String, model: String) {
            node("model.setup.endpoint").performProductScrollTo().performTextReplacement(endpoint)
            val field = node("model.setup.modelID").performProductScrollTo()
            field.performTextReplacement(model)
            field.performImeAction()
            composeRule.waitForIdle()
        }
        fun save(endpoint: String, model: String, image: String, editing: Boolean = false): CanonicalModelProfile {
            // The save action sets the default. Do not invoke discovery or inference.
            node("model.setup.endpoint").assert(hasText(endpoint))
            node("model.setup.modelID").assert(hasText(model))
            val button = node("model.setup.save")
            if (!editing) button.performProductScrollTo()
            button.assertIsDisplayed().assert(isEnabled())
            if (editing) captureScreenshot("android-provider-edit.png")
            button.performProductClick()
            composeRule.waitUntil(15_000) {
                composeRule.onAllNodesWithTag("model.setup.endpoint").fetchSemanticsNodes().isEmpty() &&
                    composeRule.onAllNodesWithText(model).fetchSemanticsNodes().isNotEmpty() &&
                    composeRule.onAllNodesWithText(context.getString(R.string.models_endpoint_saved)).fetchSemanticsNodes().isNotEmpty()
            }
            val profile = store.configuredApiModelProfiles().single()
            assertEquals(model, profile.modelName)
            assertEquals(endpoint, Json.parseToJsonElement(profile.sourceJson).jsonObject.getValue("baseURL").jsonPrimitive.content)
            assertTrue(profile.selected && store.resolveApiProfile(profile).second.isBlank())
            val item = profile.toConfiguredModelInfo()
            assertEquals(item, runBlocking { com.nola.data.local.AppDefaultModel(prefs, runtime).current(listOf(item)) })
            node(MODEL_ROW_TEST_TAG_PREFIX + profile.id).performProductScrollTo().assertIsDisplayed()
            captureScreenshot(image)
            return profile
        }

        val endpoint = "https://example.invalid/v1"
        val model = "editor-draft"
        waitForWorkspaceReady()
        selectTab(R.string.tab_connections)
        val computer = node("connections.section.2").assertIsSelected()
        node("models.connection.host").assertIsDisplayed()
        captureScreenshot("android-provider-unpaired.png")
        val selector = computer.fetchSemanticsNode().boundsInWindow
        node("connections.section.0").performProductClick().assertIsSelected()
        node("models.chatgpt.sign_in").assertIsDisplayed()
        composeRule.onNodeWithTag("model.setup.endpoint").assertDoesNotExist()
        val api = node("models.connection.api").assertIsDisplayed()
        captureScreenshot("android-provider-choices.png")
        api.performProductClick()
        fill(endpoint, model)
        api.performProductScrollTo().performProductClick()
        composeRule.waitUntil(5_000) { composeRule.onAllNodesWithTag("model.setup.endpoint").fetchSemanticsNodes().isEmpty() }
        api.performProductClick()
        node("model.setup.endpoint").assert(hasText(endpoint))
        node("model.setup.modelID").assert(hasText(model))
        // The connection switch stays available even deep in a form. Switching
        // away and back must leave this provider draft and the tab strip intact.
        val unselected = node("connections.section.2").assertIsDisplayed()
        assertEquals(selector.top, unselected.fetchSemanticsNode().boundsInWindow.top, 1f)
        unselected.performProductClick().assertIsSelected()
        node("models.connection.host").assertIsDisplayed()
        node("connections.section.0").performProductClick().assertIsSelected()
        node("model.setup.endpoint").assert(hasText(endpoint))
        selectTab(R.string.tab_workbench)
        node("workbench.library").performProductClick().assertIsSelected()
        node("information.search").assertIsDisplayed()
        selectTab(R.string.tab_connections)
        node("connections.section.0").assertIsSelected()
        node("model.setup.endpoint").assert(hasText(endpoint))
        node("model.setup.modelID").performProductScrollTo().assert(hasText(model))
        assertTrue(store.configuredApiModelProfiles().isEmpty())
        captureScreenshot("android-provider-draft.png")
        val first = save(endpoint, model, "android-provider-saved.png")

        // Prime General's retained ViewModel, then edit the model on another
        // tab. Returning to the picker must re-read the same Core profile.
        fun openGeneral() {
            selectTab(R.string.tab_settings)
            composeRule.onNodeWithText(context.getString(R.string.settings_general)).performProductScrollTo().performProductClick()
            node("models.subagent_routing.toggle").performProductScrollTo().assertIsDisplayed()
        }
        openGeneral()
        instrumentation.sendKeyDownUpSync(android.view.KeyEvent.KEYCODE_BACK)
        selectTab(R.string.tab_connections)
        node("connections.section.0").assertIsSelected()
        node("models.row.menu." + first.id).performProductScrollTo().performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.intelligence_edit)).performProductClick()
        node("model.setup.endpoint").assert(hasText(endpoint))
        node("model.setup.modelID").assert(hasText(model))
        val updatedEndpoint = "https://edited.example.invalid/v1"
        val updatedModel = "editor-checked"
        fill(updatedEndpoint, updatedModel)
        val edited = save(updatedEndpoint, updatedModel, "android-provider-edited.png", editing = true)
        assertEquals(first.id, edited.id)
        assertEquals(updatedModel, edited.displayName)
        assertTrue(edited.revision > first.revision)
        openGeneral()
        node("models.subagent_routing.toggle").performProductClick()
        node("models.subagent_routing.default").performProductScrollTo().performProductClick()
        val option = "$updatedModel · edited.example.invalid"
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodesWithText(option).fetchSemanticsNodes().size == 1
        }
        composeRule.onNodeWithText(option).assertIsDisplayed()
        composeRule.onNodeWithText(model, substring = true).assertDoesNotExist()
        captureScreenshot("android-provider-routing.png")
        // An edit changes the model shown in the picker but preserves the
        // profile referenced by existing routing rules.
        composeRule.onNodeWithText(option).performProductClick()
        composeRule.waitUntil(10_000) { runtime.subagentRoutingConfig().defaultSubagentModel == edited.id }
        node("models.subagent_routing.default").assert(hasText(option))
    }

    /** A real Host and the app's normal first pairing flow. No model request or pre-installed account. */
    /** Only the explicitly requested, metered loopback Host scenario can send a prompt. */
    @Test
    fun pairedHostQuestionAndQueue() {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Requires an isolated OpenAI Host", args.getString("testQueue") == "true")
        requireIsolatedProductTestUser(context)
        val origin = requireNotNull(args.getString("testHostUrl"))
        require(origin.matches(Regex("""http://127\.0\.0\.1:[0-9]{1,5}""")))
        val token = File(context.filesDir, "nola-host-e2e-token").let { file ->
            try { file.readText().trim() } finally { file.delete() }
        }
        fun shown(tag: String, timeout: Long = 15_000): SemanticsNodeInteraction {
            composeRule.waitUntil(timeout) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().size == 1 }
            return composeRule.onNodeWithTag(tag).assertIsDisplayed()
        }
        fun action(resource: Int) = hasContentDescription(context.getString(resource)) and isEnabled()
        val client = com.nola.di.NetworkModule.provideKtorClient()
        try {
            val peer = com.nola.data.remote.api.WebHostApiService(client,
                com.nola.di.NetworkModule.provideSseClient(client), com.nola.data.remote.api.WebHostHttpClientFactory(client))
            val host = com.nola.llm.provider.WebAgentProvider.Config(origin, token,
                expectedHostId = requireNotNull(args.getString("testHostId")), clientId = "android-queue-observer")
            val owner = runBlocking {
                peer.v2CreateConversation(origin, token, "Android", permission = AndroidAgentPermissionMode.Cautious)
            }
            fun snapshot() = runBlocking { peer.getConversationRuntimeSnapshot(origin, token, owner) }
            waitForWorkspaceReady()
            shown("chat.handoff.choose").performProductClick()
            composeRule.onNodeWithTag("models.host.url").performProductScrollTo().performTextReplacement(origin)
            composeRule.onNodeWithTag("models.host.token").performProductScrollTo().performTextReplacement(token)
            composeRule.onNodeWithText(context.getString(R.string.models_save_and_verify)).performProductClick()
            shown("chat.handoff.row.$owner").performProductClick()
            shown("chat.handoff.confirm").performProductClick()
            shown("chat.handoff.return")
            val editor = "chat.composer.input"
            shown(editor).performTextReplacement("请立即且只调用一次 request_user_input 工具，问题为“报告使用哪种格式？”，选项为“Markdown”和“纯文本”。必须通过工具等待我的选择。收到答案后仅复述答案。")
            composeRule.waitUntil(10_000) { composeRule.onAllNodes(action(R.string.chat_send)).fetchSemanticsNodes().size == 1 }
            composeRule.onNode(action(R.string.chat_send)).performProductClick()
            shown("chat.v2.userQuestionCard", 60_000)
            assertEquals(1, snapshot().pendingQuestions().size)
            shown("chat.v2.question.skip")
            captureScreenshot("android-queue-question.png")

            val messages = listOf("检查标题", "补上目录", "核对第三章", "确认最后一页")
            for ((index, text) in messages.withIndex()) {
                shown(editor).performTextReplacement(text)
                composeRule.waitUntil(10_000) { composeRule.onAllNodes(action(R.string.chat_queue_send)).fetchSemanticsNodes().size == 1 }
                composeRule.onNode(action(R.string.chat_queue_send)).assertIsDisplayed().performProductClick()
                composeRule.waitUntil(10_000) { snapshot().queuedMessages.size == index + 1 }
            }
            val queued = snapshot().queuedMessages
            assertEquals(messages, queued.map { it.content })
            val jump = "chat.queue.jump"
            shown(jump).performTouchInput { click() }
            composeRule.waitUntil(8_000) { composeRule.onAllNodesWithText(context.getString(R.string.chat_queue_to_first)).fetchSemanticsNodes().isNotEmpty() }
            shown("chat.queue.remove.${queued.last().id}")
            captureScreenshot("android-queue-end.png")
            shown(jump).performTouchInput { click() }
            composeRule.waitUntil(8_000) { composeRule.onAllNodesWithText(context.getString(R.string.chat_queue_to_last)).fetchSemanticsNodes().isNotEmpty() }
            shown("chat.queue.remove.${queued.first().id}")
            captureScreenshot("android-queue-start.png")

            val draft = "SAVED-DRAFT"
            shown(editor).performTextReplacement(draft)
            val answer = shown("chat.v2.question.input")
            fun assertAnswerFullyVisible() {
                val node = answer.fetchSemanticsNode()
                assertTrue("The queue or keyboard clips the answer field", node.boundsInRoot.height >= node.size.height - 1)
            }
            assertAnswerFullyVisible()
            answer.performTouchInput { click() }
            answer.performTextReplacement("BLUE")
            composeRule.waitUntil(10_000) {
                composeRule.runOnUiThread { composeRule.activity.window.decorView.rootWindowInsets?.isVisible(android.view.WindowInsets.Type.ime()) == true }
            }
            composeRule.onNode(action(R.string.chat_stop)).assertIsDisplayed()
            val submit = action(R.string.chat_v2_question_submit) and hasAnyAncestor(hasTestTag("chat.v2.userQuestionCard"))
            composeRule.onNode(submit).assertIsDisplayed()
            composeRule.onNodeWithTag("chat.transcript.followLatest").assertDoesNotExist()
            assertAnswerFullyVisible()
            shown("chat.v2.question.skip")
            captureScreenshot("android-queue-keyboard.png")
            for (item in queued) {
                shown("chat.queue.remove.${item.id}").performProductClick()
                composeRule.waitUntil(10_000) { snapshot().queuedMessages.none { it.id == item.id } }
            }
            shown("chat.v2.question.input").assert(hasText("BLUE"))
            composeRule.onNode(submit).performTouchInput { click() }
            composeRule.waitUntil(45_000) {
                composeRule.onAllNodesWithTag("chat.v2.userQuestionCard").fetchSemanticsNodes().isEmpty() &&
                    snapshot().let { it.pendingInteractions.isEmpty() && it.activeRunId == null && it.queuedMessages.isEmpty() }
            }
            shown(editor).assert(hasText(draft))
            // The observer has no lease and must not see any chat content until handback.
            try {
                runBlocking { peer.transcriptPage(host, owner, 0L, null, "zh-Hans") }
                error("An unleased host client could read an active handoff")
            } catch (locked: com.nola.data.remote.api.WebHostStatusException) {
                assertEquals(409, locked.statusCode)
                assertEquals("conversation_locked", locked.errorCode)
            }
            captureScreenshot("android-queue-answer.png")

            val command = "sleep 3 && echo NOLA_STEP"
            shown(editor).performTextReplacement("只调用一次 bash，command 必须为 `$command`，description 必须是“检查命令”。等待工具结果。若被拒绝，只回复 CANCELLED，不要重试或提问。")
            composeRule.waitUntil(10_000) { composeRule.onAllNodes(action(R.string.chat_send)).fetchSemanticsNodes().size == 1 }
            composeRule.onNode(action(R.string.chat_send)).performProductClick()
            shown("permission.review", 60_000).assert(hasText(command))
            val approval = snapshot().pendingApprovals().single()
            shown("permission.copy").performTouchInput { click() }
            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as android.content.ClipboardManager
            assertEquals(command, composeRule.runOnUiThread { clipboard.primaryClip?.getItemAt(0)?.text?.toString() })
            captureScreenshot("android-queue-permission.png")
            shown("permission.deny.${approval.requestId}").performTouchInput { click() }
            // A live model can ask a follow-up after a denial. Never grant
            // another approval. Stop that question through the actual UI.
            composeRule.waitUntil(45_000) {
                snapshot().let { it.pendingApprovals().isEmpty() && (it.activeRunId == null || it.pendingQuestions().isNotEmpty()) }
            }
            if (snapshot().pendingQuestions().isNotEmpty()) {
                shown("chat.v2.userQuestionCard")
                composeRule.onNode(action(R.string.chat_stop)).assertIsDisplayed().performProductClick()
            }
            composeRule.waitUntil(45_000) { snapshot().let { it.pendingInteractions.isEmpty() && it.activeRunId == null } }
            assertTrue(composeRule.onAllNodesWithTag("permission.review").fetchSemanticsNodes().isEmpty())
            shown("chat.handoff.return").performProductClick()
            composeRule.waitUntil(10_000) { !runBlocking { peer.handoffStatus(host, owner).active } }
            val history = runBlocking { peer.transcriptPage(host, owner, 0L, null, "zh-Hans") }
            assertTrue(history.text.contains("BLUE"))
            assertFalse(history.text.contains(draft))
        } finally {
            client.close()
        }
    }

    @Test
    fun pairedComputerConversationHandoff() {
        val args = InstrumentationRegistry.getArguments()
        val expectedId = args.getString("testHostId")
        assumeTrue("Requires an isolated Nola Host", !expectedId.isNullOrBlank())
        requireIsolatedProductTestUser(context)
        val origin = requireNotNull(args.getString("testHostUrl"))
        require(origin.matches(Regex("""http://127\.0\.0\.1:[0-9]{1,5}""")))
        val token = File(context.filesDir, "nola-host-e2e-token").let { file ->
            try { file.readText().trim() } finally { file.delete() }
        }
        fun shown(tag: String): SemanticsNodeInteraction {
            instrumentation.sendStatus(2, android.os.Bundle().apply {
                putString("nolaPhase", if (tag.startsWith("chat.handoff.row.")) "chat.handoff.row" else tag)
            })
            composeRule.waitUntil(12_000) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().size == 1 }
            return composeRule.onNodeWithTag(tag).assertIsDisplayed()
        }
        val client = com.nola.di.NetworkModule.provideKtorClient()
        try {
            val peer = com.nola.data.remote.api.WebHostApiService(client,
                com.nola.di.NetworkModule.provideSseClient(client), com.nola.data.remote.api.WebHostHttpClientFactory(client))
            val host = com.nola.llm.provider.WebAgentProvider.Config(origin, token,
                expectedHostId = requireNotNull(expectedId), clientId = "android-handoff-observer")
            val title = "Nola Android"
            val historyId = args.getString("testHistoryConversationId")
            val historyMarker = args.getString("testHistoryMarker")
            require((historyId == null && historyMarker == null) ||
                (!historyId.isNullOrBlank() && !historyMarker.isNullOrBlank()))
            val (owner, busy) = runBlocking {
                val owner = historyId ?: peer.v2CreateConversation(origin, token, title, permission = AndroidAgentPermissionMode.Cautious)
                if (historyMarker != null) {
                    val transcript = peer.transcriptPage(host, owner, 0L, null, "zh-Hans")
                    assertEquals(title, transcript.title)
                    assertTrue(transcript.text.contains(historyMarker))
                }
                owner to peer.v2CreateConversation(origin, token, title, permission = AndroidAgentPermissionMode.Cautious)
            }
            fun status() = runBlocking { peer.handoffStatus(host, owner) }
            waitForWorkspaceReady()
            val entry = shown("chat.handoff.choose")
            val create = shown("chat.conversations.new").fetchSemanticsNode().boundsInWindow
            val chooser = entry.fetchSemanticsNode().boundsInWindow
            assertEquals(create.center.y, chooser.center.y, 1f)
            assertTrue(chooser.right <= create.left + 1f)
            composeRule.waitUntil(15_000) {
                composeRule.onAllNodes(hasTestTag("chat.conversations.list") or hasTestTag("chat.conversations.empty"))
                    .fetchSemanticsNodes().isNotEmpty()
            }
            captureScreenshot("android-handoff-entry.png")
            entry.performProductClick()
            shown("models.host.sheet.peer.lan")
            captureScreenshot("android-handoff-pairing.png")
            composeRule.onNodeWithTag("models.host.url").performProductScrollTo().performTextReplacement(origin)
            composeRule.onNodeWithTag("models.host.token").performProductScrollTo().performTextReplacement(token)
            composeRule.onNodeWithText(composeRule.activity.getString(R.string.models_save_and_verify)).performProductClick()
            shown("chat.handoff.search")
            composeRule.onNodeWithTag("models.host.token").assertDoesNotExist()
            val row = "chat.handoff.row.$owner"
            val unavailable = "chat.handoff.row.$busy"
            val confirmedComputer: String
            try {
                shown(row).assert(isEnabled()).assert(hasText("#" + owner.takeLast(8), substring = true))
                shown(unavailable).assert(isEnabled()).assert(hasText("#" + busy.takeLast(8), substring = true))
            } finally {
                // The pairing form is already gone. Keep the directory evidence
                // even when an IME or sheet transition hides one of its rows.
                captureScreenshot("android-handoff-directory.png")
            }
            val other = com.nola.data.remote.api.HandoffLease(host, busy, System::nanoTime)
            assertTrue(runBlocking { peer.changeHandoff(other, "acquire").owned })
            try {
                composeRule.waitUntil(10_000) {
                    composeRule.onAllNodes(hasTestTag("chat.handoff.refresh") and isEnabled()).fetchSemanticsNodes().isNotEmpty()
                }
                shown("chat.handoff.refresh").performProductClick()
                composeRule.waitUntil(10_000) {
                    composeRule.onAllNodes(hasTestTag(unavailable) and hasText(context.getString(R.string.handoff_busy)))
                        .fetchSemanticsNodes().isNotEmpty()
                }
                shown(unavailable).assertIsNotEnabled()
                shown(row).assert(isEnabled())
                captureScreenshot("android-handoff-directory.png")
                // Recompose the search results with the keyboard up, open a row
                // and cancel repeatedly before the one explicit acquisition.
                for (term in listOf(title, "Android", "Nola")) {
                    val search = shown("chat.handoff.search")
                    search.performTextReplacement(term)
                    search.performImeAction()
                    shown(row).assert(isEnabled()).performProductScrollTo().performProductClick()
                    shown("chat.handoff.cancel").performProductClick()
                    assertFalse(status().active)
                }
                // Pick directly from search without dismissing the IME first.
                shown("chat.handoff.search").performTouchInput { click() }
                shown(row).performProductScrollTo().performProductClick()
                val confirm = shown("chat.handoff.confirm").assert(isEnabled())
                composeRule.onNodeWithText(owner).assertIsDisplayed()
                captureScreenshot("android-handoff-confirm.png")
                assertFalse(status().active)
                // A semantics click can activate a button behind the keyboard.
                // Route this tap through Android's window dispatch instead.
                val position = confirm.fetchSemanticsNode().boundsInWindow.center
                val downTime = SystemClock.uptimeMillis()
                for (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)) {
                    val event = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), action, position.x, position.y, 0)
                    try {
                        event.source = InputDevice.SOURCE_TOUCHSCREEN
                        instrumentation.sendPointerSync(event)
                    } finally {
                        event.recycle()
                    }
                }
                val giveBack = shown("chat.handoff.return")
                assertTrue(status().let { it.active && !it.owned })
                confirmedComputer = shown("chat.handoff.source").fetchSemanticsNode().config[SemanticsProperties.Text].single().text
                fun verifyHistory(evidenceName: String) {
                    try {
                        if (historyMarker != null) {
                            // A fetched Compose collection retains the IDs it first matched, even
                            // when that list was empty. Reuse the matcher and requery the live tree.
                            val original = hasText(historyMarker, substring = true)
                            composeRule.waitUntil(15_000) {
                                composeRule.onAllNodes(original, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
                            }
                            composeRule.onNode(original, useUnmergedTree = true).assertIsDisplayed()
                            composeRule.onNodeWithText(
                                context.getString(R.string.chat_ask_host_placeholder, confirmedComputer),
                                useUnmergedTree = true,
                            ).assertIsDisplayed()
                        }
                    } finally {
                        // A lease can be confirmed before the first messages arrive.
                        captureScreenshot(evidenceName)
                    }
                }
                verifyHistory("android-handoff-active.png")
                giveBack.performProductClick()
                composeRule.waitUntil(10_000) { !status().active }
                shown("chat.handoff.choose").assert(isEnabled())
                assertEquals(AndroidAgentPermissionMode.Cautious, runBlocking { peer.conversationPermissionMode(origin, token, owner, "") })
                composeRule.onNode(hasTestTag("chat.bookmark.source") and
                    hasText(context.getString(R.string.handoff_source, confirmedComputer)), useUnmergedTree = true).assertIsDisplayed()
                captureScreenshot("android-handoff-returned.png")

                // A second visit uses the existing local bookmark. It must still
                // read the chosen Host chat instead of presenting an empty editor.
                if (historyMarker != null) {
                    selectTab(R.string.tab_connections)
                    shown("models.host.handoff").performProductClick()
                    shown(row)
                    shown("chat.handoff.close").performProductClick()
                    shown("connections.section.2").assertIsSelected()
                    assertFalse(status().active)
                    shown("models.host.handoff").performProductClick()
                    shown(row).performProductScrollTo().performProductClick()
                    // A different device may acquire the chat while this confirmation
                    // is visible. Stay in the picker, preserve its lease and require
                    // a fresh selection after it releases the chat.
                    val rival = com.nola.data.remote.api.WebHostApiService(client,
                        com.nola.di.NetworkModule.provideSseClient(client), com.nola.data.remote.api.WebHostHttpClientFactory(client))
                    val competitor = com.nola.data.remote.api.HandoffLease(host, owner, System::nanoTime)
                    assertTrue(runBlocking { rival.changeHandoff(competitor, "acquire").owned })
                    try {
                        shown("chat.handoff.confirm").performProductClick()
                        shown("chat.handoff.retry")
                        composeRule.onNodeWithText(context.getString(R.string.handoff_locked)).assertIsDisplayed()
                        composeRule.onNodeWithTag("chat.handoff.return").assertDoesNotExist()
                        assertTrue(runBlocking { rival.handoffStatus(host, owner).owned })
                        captureScreenshot("android-handoff-conflict.png")
                    } finally {
                        runBlocking { rival.changeHandoff(competitor, "release") }
                    }
                    shown("chat.handoff.retry").performProductClick()
                    shown(row).performProductScrollTo().performProductClick()
                    assertFalse(status().active)
                    shown("chat.handoff.confirm").performProductClick()
                    val relinquish = shown("chat.handoff.return")
                    assertTrue(status().let { it.active && !it.owned })
                    verifyHistory("android-handoff-reopened.png")
                    relinquish.performProductClick()
                    composeRule.waitUntil(10_000) { !status().active }
                    shown("chat.handoff.choose").assert(isEnabled())
                }
            } finally {
                runBlocking { peer.changeHandoff(other, "release") }
            }
            selectTab(R.string.tab_connections)
            shown("connections.section.2").assertIsSelected()
            shown("models.host.handoff")
            shown("models.host.makeDefault").assert(isEnabled())
            val overview = hasAnyAncestor(hasTestTag("models.host.overview"))
            composeRule.onNode(hasTestTag("models.host.handoff") and overview).assertIsDisplayed()
            composeRule.onNode(overview and hasText(confirmedComputer), useUnmergedTree = true).assertIsDisplayed()
            captureScreenshot("android-handoff-connections.png")
            shown("connections.section.0").performProductClick().assertIsSelected()
            shown("models.connection.api").assertIsDisplayed()
            composeRule.onNodeWithTag("model.setup.endpoint").assertDoesNotExist()
            captureScreenshot("android-handoff-providers.png")
            selectTab(R.string.tab_workbench)
            shown("workbench.activity").assertIsSelected()
            val automationFilter = composeRule.onNodeWithText(context.getString(R.string.activity_tab_automation))
            automationFilter.performProductClick().assertIsSelected()
            captureScreenshot("android-handoff-activity.png")
            shown("workbench.library").performProductClick().assertIsSelected()
            shown("information.search").performTextReplacement("Nola")
            shown("information.search").performImeAction()
            shown("workbench.activity").performProductClick()
            automationFilter.assertIsSelected()
            shown("workbench.library").performProductClick()
            shown("information.search").assert(hasText("Nola"))
            // Clear the restored query through its visible action. Re-focusing the
            // editor here queues an IME show that can consume Back on the next page.
            composeRule.onNodeWithContentDescription(context.getString(R.string.notifications_clear_search))
                .performProductClick()
            shown("information.search").assert(hasText("Nola").not())
            val computer = shown("information.host").assert(hasText(context.getString(R.string.information_host_paired)))
            computer.assert(hasText(confirmedComputer))
            captureScreenshot("android-handoff-library.png")
            computer.performProductClick()
            shown("connections.section.2").assertIsSelected()
            shown("models.host.handoff")
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                val window = composeRule.activity.window.decorView
                composeRule.waitUntil(5_000) {
                    composeRule.runOnUiThread { window.rootWindowInsets?.isVisible(android.view.WindowInsets.Type.ime()) == false }
                }
            }
            instrumentation.sendKeyDownUpSync(android.view.KeyEvent.KEYCODE_BACK)
            shown("workbench.library").assertIsSelected()
            selectTab(R.string.tab_settings)
            composeRule.onNodeWithText(context.getString(R.string.settings_general)).assertIsDisplayed()
            composeRule.onNodeWithText(context.getString(R.string.models_title)).assertDoesNotExist()
            composeRule.onNodeWithText(context.getString(R.string.models_service_tab)).assertDoesNotExist()
            captureScreenshot("android-handoff-settings.png")
            selectTab(R.string.tab_workbench)
            shown("workbench.library").assertIsSelected()
            selectTab(R.string.tab_connections)
            shown("connections.section.0").assertIsSelected()
            shown("connections.section.2").performProductClick()
            shown("models.host.handoff").performProductClick()
            shown("chat.handoff.row.$owner")
            assertFalse(status().active)
            shown("chat.handoff.close").performProductClick()
            shown("connections.section.2").assertIsSelected()
            val secondUrl = args.getString("testOtherHostUrl") ?: return
            val secondId = requireNotNull(args.getString("testOtherHostId"))
            require(secondUrl.matches(Regex("""http://127\.0\.0\.1:[0-9]{1,5}""")) && secondUrl != origin)
            require(secondId.isNotBlank() && secondId != expectedId)
            val secondToken = File(context.filesDir, "nola-other-host-e2e-token").let { file ->
                try { file.readText().trim() } finally { file.delete() }
            }
            val second = host.copy(hostBaseUrl = secondUrl, token = secondToken, expectedHostId = secondId)
            val prefs = EntryPointAccessors.fromApplication(context.applicationContext,
                com.nola.ui.screen.chat.ChatArtifactHostEntryPoint::class.java).preferenceDataStore()
            val desktopModel = com.nola.domain.model.ModelInfo("web-host", "Nola Desktop",
                com.nola.domain.model.ModelInfo.ModelSource.WebHost)
            val studioName = "Nola Studio · Mobile Release Team · Design and Development Workstation"
            val secondOwner = runBlocking {
                val firstProfile = requireNotNull(prefs.activeWebHostProfileId())
                assertEquals(expectedId, prefs.pairedWebHost()?.identity)
                assertEquals(null, prefs.deviceDefault(listOf(desktopModel)))
                assertEquals(secondId, peer.getAgentSettings(secondUrl, secondToken).hostIdentity?.id)
                prefs.saveWebHostConfig(secondUrl, secondToken, verifiedHostId = secondId)
                prefs.renameWebHost(requireNotNull(prefs.activeWebHostProfileId()), studioName)
                prefs.renameWebHost(firstProfile, "Nola Desktop")
                assertEquals(expectedId, prefs.selectActiveWebHost(firstProfile)?.identity)
                peer.v2CreateConversation(secondUrl, secondToken, title, permission = AndroidAgentPermissionMode.Cautious)
            }
            selectTab(R.string.tab_connections)
            shown("connections.section.2").performProductClick().assertIsSelected()
            shown("models.host.makeDefault").assert(isEnabled()).performProductClick()
            val defaultLabel = context.getString(R.string.host_roster_active_badge)
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodesWithText(defaultLabel, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
            }
            composeRule.onNodeWithText(defaultLabel, useUnmergedTree = true).assertIsDisplayed()
            composeRule.onNode(overview and hasText("Nola Desktop"), useUnmergedTree = true).assertIsDisplayed()
            composeRule.onNodeWithTag("models.host.makeDefault").assertDoesNotExist()
            captureScreenshot("android-handoff-default.png")
            selectTab(R.string.tab_workbench)
            shown("workbench.library").assertIsSelected()
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodes(hasTestTag("information.host") and hasText(defaultLabel)).fetchSemanticsNodes().size == 1
            }
            shown("information.host").assert(hasText("Nola Desktop"))
            captureScreenshot("android-handoff-default-library.png")
            selectTab(R.string.tab_chat)
            fun checkFirstHostUntouched() = runBlocking {
                assertFalse(peer.handoffStatus(host, owner).active)
                assertFalse(peer.handoffStatus(host, busy).active)
                assertEquals(expectedId, prefs.pairedWebHost()?.identity)
                assertEquals(desktopModel, prefs.deviceDefault(listOf(desktopModel)))
            }
            shown("chat.handoff.choose").performProductClick()
            shown("chat.handoff.row.$owner")
            shown("chat.handoff.switch").performProductClick()
            val studio = composeRule.onNodeWithText(studioName).assertIsDisplayed()
            captureScreenshot("android-handoff-computers.png")
            studio.performProductClick()
            shown("chat.handoff.row.$secondOwner").performProductClick()
            composeRule.onNodeWithTag("chat.handoff.row.$owner").assertDoesNotExist()
            assertFalse(runBlocking { peer.handoffStatus(second, secondOwner).active })
            shown("chat.handoff.confirm").performProductClick()
            val giveBack = shown("chat.handoff.return")
            assertTrue(runBlocking { peer.handoffStatus(second, secondOwner) }.let { it.active && !it.owned })
            checkFirstHostUntouched()
            val editable = hasTestTag("chat.composer.input") and isEnabled()
            val draft = "Nola Studio — unsent"
            composeRule.waitUntil(15_000) { composeRule.onAllNodes(editable).fetchSemanticsNodes().size == 1 }
            composeRule.onNode(editable).performTextReplacement(draft)
            val source = shown("chat.handoff.source").assert(hasText(studioName))
            captureScreenshot("android-handoff-other.png")
            // Measure visible bounds in actual pixels. Converting both edges
            // independently to dp can round a 48 dp target below 48.
            val button = giveBack.assertIsDisplayed().assert(isEnabled()).fetchSemanticsNode().boundsInRoot
            val minTouch = with(composeRule.density) { 48.dp.roundToPx() }
            assertTrue("Return control bounds $button; minimum ${minTouch}px",
                button.height >= minTouch && button.width >= minTouch)
            assertTrue(source.fetchSemanticsNode().boundsInRoot.right <= button.left)
            giveBack.performProductClick()
            composeRule.waitUntil(10_000) { !runBlocking { peer.handoffStatus(second, secondOwner).active } }
            checkFirstHostUntouched()
            val desktopSource = context.getString(R.string.handoff_source, "Nola Desktop")
            val studioSource = context.getString(R.string.handoff_source, studioName)
            val sourceTag = hasTestTag("chat.bookmark.source")
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodes(sourceTag and hasText(desktopSource), useUnmergedTree = true).fetchSemanticsNodes().size == 1 &&
                    composeRule.onAllNodes(sourceTag and hasText(studioSource), useUnmergedTree = true).fetchSemanticsNodes().size == 1 &&
                    composeRule.onAllNodesWithTag("chat.handoff.return").fetchSemanticsNodes().isEmpty()
            }
            composeRule.onNode(sourceTag and hasText(desktopSource), useUnmergedTree = true).assertIsDisplayed()
            composeRule.onNode(sourceTag and hasText(studioSource), useUnmergedTree = true).assertIsDisplayed()
            composeRule.onNodeWithText(draft, substring = true, useUnmergedTree = true).assertIsDisplayed()
            captureScreenshot("android-handoff-bookmarks.png")
            shown("chat.handoff.choose").performProductClick()
            shown("chat.handoff.row.$owner")
            shown("chat.handoff.switch").performProductClick()
            composeRule.onNodeWithText(studioName).performProductClick()
            shown("chat.handoff.row.$secondOwner").performProductClick()
            shown("chat.handoff.confirm").performProductClick()
            shown("chat.handoff.return")
            composeRule.waitUntil(15_000) { composeRule.onAllNodes(editable and hasText(draft)).fetchSemanticsNodes().size == 1 }
            shown("chat.handoff.return").performProductClick()
            composeRule.waitUntil(10_000) { !runBlocking { peer.handoffStatus(second, secondOwner).active } }
            checkFirstHostUntouched()

            // The saved Connections tab predates this second pairing. It must
            // pick up the new computer without a manual refresh or a switch.
            selectTab(R.string.tab_connections)
            shown("connections.section.2").assertIsSelected()
            val studioProfile = runBlocking { prefs.listSavedWebHosts().single { it.identity == secondId } }
            val studioItem = hasAnyAncestor(hasTestTag("models.host.roster.item." + studioProfile.id))
            val studioTitle = studioItem and hasText(studioName)
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodes(studioTitle, useUnmergedTree = true).fetchSemanticsNodes().size == 1
            }
            composeRule.onNode(studioTitle, useUnmergedTree = true).performProductScrollTo().assertIsDisplayed()
            checkFirstHostUntouched()

            // Lose only the disposable second Host's credential. Its saved row
            // must offer fresh pairing, without reusing the first Host's token.
            assertTrue(runBlocking { prefs.activeWebHostProfileId() } != studioProfile.id)
            val restoreCredential = SecureTokenStore(context).removeHostCredentials(studioProfile.id, emptySet(), active = false)
            try {
                shown("models.refresh").performProductClick()
                val needsPairing = studioItem and hasText(context.getString(R.string.host_status_pair_again))
                composeRule.waitUntil(15_000) {
                    composeRule.onAllNodes(needsPairing, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
                }
                composeRule.onNode(needsPairing, useUnmergedTree = true).performProductScrollTo().assertIsDisplayed()
                captureScreenshot("android-handoff-repair.png")
                composeRule.onNode(studioItem and hasText(context.getString(R.string.host_roster_reconnect)))
                    .performProductScrollTo().performProductClick()
                composeRule.onNodeWithTag("models.host.url").performProductScrollTo().assert(hasText(secondUrl))
                assertTrue(composeRule.onNodeWithTag("models.host.token")
                    .fetchSemanticsNode().config[SemanticsProperties.EditableText].text.isEmpty())
                checkFirstHostUntouched()
            } finally {
                restoreCredential()
            }
        } finally {
            client.close()
        }
    }

    @Test
    fun conversationAccessAndHostRecovery() {
        val args = InstrumentationRegistry.getArguments()
        val origin = args.getString("testHostUrl")
        assumeTrue("A paired Host fixture is required for the Host round trip", !origin.isNullOrBlank())
        requireIsolatedProductTestUser(context)
        val token = args.getString("testHostToken") ?: File(context.filesDir, "nola-host-e2e-token").let { file ->
            try { file.readText().trim() } finally { file.delete() }
        }
        try {
            verifyChatHostRoundTrip(requireNotNull(origin), token)
            if (args.getString("isolatedAvdRunId") != null && args.getString("testHostExpectedReply") == null) {
                verifyPairedBotAndEditor()
                verifyWorkerDispatch()
                verifyEmbeddedGoalScheduling()
                verifyAndroidModelEditing()
            }
        } catch (failure: Throwable) {
            runCatching { captureScreenshot("android-host-failure.png") }
            throw failure
        }
    }

    @Test
    fun conversationAccessRetriesFailedReadAndWrite() {
        var reads = 0
        var writes = 0
        composeRule.activityRule.scenario.onActivity { activity ->
            activity.setContent {
                NolaTheme {
                    ConversationAccessSheet(
                        remote = false, agentMode = true, supportsTools = true,
                        load = {
                            if (++reads == 1) error("transient read failure")
                            emptySet()
                        },
                        change = { group, allowed ->
                            assertEquals("web", group)
                            assertEquals(false, allowed)
                            if (++writes == 1) error("transient write failure")
                            setOf(group)
                        },
                        loadSources = { emptyList() }, changeSource = { _, _ -> emptyList() },
                        openDataSources = {}, openSettings = {}, openModels = {}, openHost = {}, dismiss = {}
                    )
                }
            }
        }
        val retry = composeRule.onNodeWithText(context.getString(R.string.common_retry))
        retry.performProductClick()
        val web = composeRule.onNodeWithTag("chat.access.web")
        web.assertIsOn().performProductClick()
        retry.assertIsDisplayed().performProductClick()
        web.assertIsOff()
        assertEquals(2, reads)
        assertEquals(2, writes)
    }

    // Only called with the disposable AVD marker and the real PNG served by
    // the paired Host. Exercise Android's system picker and URI permissions.
    private fun selectFixturePhoto() {
        val fixture = File(context.filesDir, "nola-host-e2e-photo")
        val resolver = context.contentResolver
        val photo = requireNotNull(resolver.insert(Media.EXTERNAL_CONTENT_URI, android.content.ContentValues().apply {
            put(Media.DISPLAY_NAME, "Nola-" + UUID.randomUUID() + ".png")
            put(Media.MIME_TYPE, "image/png")
            put(Media.IS_PENDING, 1)
        }))
        requireNotNull(resolver.openOutputStream(photo)).use {
            it.write(android.util.Base64.decode(fixture.readBytes(), android.util.Base64.DEFAULT))
        }
        resolver.update(photo, android.content.ContentValues().apply { put(Media.IS_PENDING, 0) }, null, null)
        val automation = instrumentation.uiAutomation
        val info = automation.serviceInfo
        val flags = info.flags
        info.flags = flags or android.accessibilityservice.AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS
        automation.serviceInfo = info
        val observed = linkedSetOf<String>()
        fun choose(node: AccessibilityNodeInfo): Boolean {
            val id = node.viewIdResourceName?.substringAfterLast('/') ?: ""
            if (id.isNotEmpty()) observed += id
            if (id == "icon_thumbnail" || id == "icon_photo" || id == "photo_grid_item") {
                var target: AccessibilityNodeInfo? = node
                while (target != null) {
                    if (target.isClickable && target.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return true
                    target = target.parent
                }
            }
            for (index in 0 until node.childCount) {
                if (node.getChild(index)?.let(::choose) == true) return true
            }
            return false
        }
        try {
            composeRule.onNodeWithTag("bot.photo").performProductClick()
            composeRule.waitUntil(12_000) {
                val root = automation.rootInActiveWindow
                root != null && root.packageName?.toString()?.contains("providers.media") == true && choose(root)
            }
        } catch (failure: Throwable) {
            throw AssertionError("System picker views $observed", failure)
        } finally {
            info.flags = flags
            automation.serviceInfo = info
        }
    }

    private fun verifyPairedBotAndEditor() {
        val runtime = EntryPointAccessors.fromApplication(
            context.applicationContext, HistoricalPartRuntimeEntryPoint::class.java,
        ).applicationRuntime()
        val botCopy = com.nola.ui.components.BotEditorStrings(context)
        val id = "bot-mobile-partner"
        val hostName = "Mobile Partner"
        val localName = "Device Partner"
        val memory = "The conversation updated memory."
        val draft = "Notes from the settings sheet."
        val merged = "$memory\n$draft"
        fun waitFor(tag: String): SemanticsNodeInteraction {
            composeRule.waitUntil(20_000) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().size == 1 }
            return composeRule.onNodeWithTag(tag)
        }
        fun getBot() = runtime.executeQuery(buildJsonObject {
            put("type", "bot_get"); put("id", id)
        }).jsonObject
        runtime.execute(buildJsonObject {
            put("type", "bot_upsert"); put("id", id); put("name", localName)
        })
        val before = getBot().getValue("docs").jsonObject
        composeRule.onNodeWithTag("chat.conversation.back").performProductClick()
        selectTab(R.string.tab_settings)
        composeRule.onNodeWithText(botCopy("title")).performProductScrollTo().performProductClick()
        waitFor("bot.start.host.$id").assertIsDisplayed()
        waitFor("bot.start.device.$id").assertIsDisplayed()
        composeRule.onNodeWithText(hostName).assertIsDisplayed()
        composeRule.onNodeWithText(localName).assertIsDisplayed()
        captureScreenshot("android-bots.png")
        waitFor("bot.edit.$id").performProductClick()
        waitFor("bot.name").assert(hasText(localName))
        waitFor("bot.save").assertIsNotEnabled()
        captureScreenshot("android-bot-editor.png")
        selectFixturePhoto()
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodesWithText(botCopy("useAvatar")).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithContentDescription(botCopy("zoom")).performTouchInput {
            click(androidx.compose.ui.geometry.Offset(width * 0.3f, height * 0.5f))
        }
        composeRule.onNodeWithContentDescription(botCopy("cropArea")).performTouchInput { swipeLeft() }
        captureScreenshot("android-bot-crop.png")
        composeRule.onNodeWithText(botCopy("useAvatar")).performProductClick()
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodesWithText(botCopy("useAvatar")).fetchSemanticsNodes().isEmpty()
        }
        waitFor("bot.role").performTextReplacement("Remember project decisions")
        waitFor("bot.tab.memory.md").performProductScrollTo().performProductClick().assertIsSelected()
        val document = waitFor("bot.document").performProductScrollTo()
        document.performTextReplacement(draft)
        document.assert(hasText(draft))
        captureScreenshot("android-bot-docs.png")
        // A real second writer updates Core while the form is still open.
        runtime.execute(buildJsonObject {
            put("type", "bot_doc_write"); put("bot_id", id); put("doc", "memory.md"); put("content", memory)
        })
        val concurrentDocs = getBot().getValue("docs").jsonObject
        assertEquals(JsonPrimitive(memory), concurrentDocs["memory_md"])
        document.assert(hasText(draft))
        waitFor("bot.save").performProductClick()
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodesWithTag("bot.reviewDraft").fetchSemanticsNodes().isNotEmpty() ||
                composeRule.onAllNodesWithTag("bot.editor").fetchSemanticsNodes().isEmpty()
        }
        val afterConflict = getBot().getValue("docs").jsonObject
        assertEquals(before["soul_md"], afterConflict["soul_md"])
        assertEquals(before["agents_md"], afterConflict["agents_md"])
        assertEquals(JsonPrimitive(memory), afterConflict["memory_md"])
        composeRule.onNodeWithTag("bot.reviewDraft").assert(hasText(draft))
        composeRule.onNodeWithText(memory).assertIsDisplayed()
        captureScreenshot("android-bot-conflict.png")
        waitFor("bot.reviewDraft").performTextReplacement(merged)
        waitFor("bot.merge").performProductClick()
        waitFor("bot.document").assert(hasText(merged))
        waitFor("bot.save").performProductClick()
        composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag("bot.editor").fetchSemanticsNodes().isEmpty() }
        val updated = getBot()
        val docs = updated.getValue("docs").jsonObject
        assertEquals(before["soul_md"], docs["soul_md"])
        assertEquals(before["agents_md"], docs["agents_md"])
        assertEquals(JsonPrimitive(merged), docs["memory_md"])
        val device = updated.getValue("bot").jsonObject
        assertTrue(device["mobile_accessible"] != JsonPrimitive(true))
        assertTrue(device["permission_profile"] == null || device["permission_profile"] == kotlinx.serialization.json.JsonNull)
        assertEquals(JsonPrimitive("Remember project decisions"), device["description"])
        val avatar = device.getValue("avatar_image").jsonPrimitive.content
        assertTrue(avatar.startsWith("data:image/jpeg;base64,"))
        val jpeg = android.util.Base64.decode(avatar.substringAfter(','), android.util.Base64.DEFAULT)
        val result = requireNotNull(android.graphics.BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size))
        assertEquals(200, result.width)
        assertEquals(200, result.height)
        result.recycle()

        // Opening a stale identity form must not undo a separate settings update.
        waitFor("bot.edit.$id").performProductClick()
        waitFor("bot.name").performTextReplacement("Unsaved name")
        runtime.execute(buildJsonObject {
            put("type", "bot_upsert"); put("id", id); put("description", "Updated elsewhere")
        })
        waitFor("bot.save").performProductClick()
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodesWithText(botCopy("settingsChanged")).fetchSemanticsNodes().isNotEmpty()
        }
        waitFor("bot.name").assert(hasText("Unsaved name"))
        captureScreenshot("android-bot-settings-conflict.png")
        assertEquals(JsonPrimitive("Updated elsewhere"), getBot().getValue("bot").jsonObject["description"])
        waitFor("bot.close").performProductClick()
        composeRule.onNodeWithText(botCopy("discard")).performProductClick()
        composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag("bot.editor").fetchSemanticsNodes().isEmpty() }
        val prior = runtime.listConversations().map { it.id }.toSet()
        waitFor("bot.start.host.$id").performProductScrollTo().performProductClick()
        waitFor("chat.botHeader").assert(hasText(hostName))
        val owner = runtime.listConversations().single { it.id !in prior }.id
        val settings = Json.parseToJsonElement(requireNotNull(runtime.loadConversationSettingsJson(owner))).jsonObject
        assertEquals(JsonPrimitive(hostName), settings["botName"])
        assertEquals(JsonPrimitive(id), settings["botId"])
        assertEquals(JsonPrimitive("cautious"), settings["permissionModeRawValue"])
        assertTrue(settings["executionHostBinding"] is JsonObject)
        val mapping = requireNotNull(runtime.productSetting(com.nola.data.repository.hostSessionKey(owner)))
        val reference = Json.parseToJsonElement(mapping.valueJson).jsonObject
        assertEquals(JsonPrimitive(owner), reference["session"])
        assertTrue(reference.getValue("host").jsonPrimitive.content.isNotBlank())
        captureScreenshot("android-bot-host-chat.png")
        waitFor("chat.conversation.back").performProductClick()
        waitFor("chat.conversation.$owner").performProductClick()
        waitFor("chat.botHeader").assert(hasText(hostName))
        assertEquals(owner, runtime.listConversations().single { it.id !in prior }.id)
        if (InstrumentationRegistry.getArguments().getString("testPermissionRetry") == "true") {
            choosePermission(AndroidAgentPermissionMode.WorkspaceAuto)
            composeRule.waitUntil(15_000) {
                runtime.conversationPermissionMode(owner) == AndroidAgentPermissionMode.WorkspaceAuto &&
                    composeRule.onAllNodes(hasTestTag("chat.composer.permissionMode") and isEnabled()).fetchSemanticsNodes().isNotEmpty()
            }
            File(context.filesDir, "nola-host-e2e-permission-owner").writeText(owner)
        }
    }

    private fun choosePermission(mode: AndroidAgentPermissionMode) {
        val picker = hasTestTag("chat.composer.permissionMode") and isEnabled()
        composeRule.waitUntil(15_000) { composeRule.onAllNodes(picker).fetchSemanticsNodes().size == 1 }
        composeRule.onNode(picker).performProductClick()
        composeRule.onNodeWithTag("chat.permissionMode.${mode.wireValue}").performProductClick()
    }

    @Test
    fun pairedPermissionRetryRetainsDraft() {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Requires the disconnected, disposable Host", args.getString("testPermissionRetry") == "true")
        requireIsolatedProductTestUser(context)
        val owner = File(context.filesDir, "nola-host-e2e-permission-owner").let { file ->
            try { file.readText().trim() } finally { file.delete() }
        }
        val runtime = EntryPointAccessors.fromApplication(
            context.applicationContext, HistoricalPartRuntimeEntryPoint::class.java
        ).applicationRuntime()
        assertEquals(AndroidAgentPermissionMode.WorkspaceAuto, runtime.conversationPermissionMode(owner))
        waitForWorkspaceReady()
        selectTab(R.string.tab_chat)
        val row = hasTestTag("chat.conversation.$owner")
        composeRule.waitUntil(15_000) { composeRule.onAllNodes(row).fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNode(row).performProductScrollTo().performProductClick()
        val editor = hasTestTag("chat.composer.input") and isEnabled()
        composeRule.waitUntil(15_000) { composeRule.onAllNodes(editor).fetchSemanticsNodes().size == 1 }
        val draft = "Keep this draft"
        composeRule.onNode(editor).performTextReplacement(draft)
        val send = hasContentDescription(context.getString(R.string.chat_send))
        composeRule.onNode(send).assert(isEnabled())
        choosePermission(AndroidAgentPermissionMode.Cautious)
        val retry = hasTestTag("chat.controls.permission.retry") and isEnabled()
        composeRule.waitUntil(20_000) { composeRule.onAllNodes(retry).fetchSemanticsNodes().size == 1 }
        composeRule.onNode(send).assertIsNotEnabled()
        assertEquals(AndroidAgentPermissionMode.WorkspaceAuto, runtime.conversationPermissionMode(owner))
        composeRule.onNodeWithTag("chat.controls.permission").performProductClick()
        composeRule.onNodeWithTag("chat-settings-scope-description").assertExists()
        val sheetBack = hasContentDescription(context.getString(R.string.common_back)) and !hasTestTag("chat.conversation.back")
        composeRule.onNode(sheetBack).performProductClick()
        composeRule.waitUntil(10_000) { composeRule.onAllNodes(sheetBack).fetchSemanticsNodes().isEmpty() }
        composeRule.onNode(retry).assertIsDisplayed()
        composeRule.onNode(editor).assert(hasText(draft))
        composeRule.onNode(send).assertIsNotEnabled()
        captureScreenshot("android-permission-failed.png")

        // The external runner restores only the temporary reverse mapping, keeping this
        // activity and its draft alive throughout an actual offline-to-online transition.
        val signal = File(context.filesDir, "nola-host-e2e-permission-online")
        composeRule.waitUntil(20_000) { signal.exists() }
        signal.delete()
        composeRule.onNode(retry).performProductClick()
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodes(retry).fetchSemanticsNodes().isEmpty() &&
                composeRule.onAllNodes(send and isEnabled()).fetchSemanticsNodes().size == 1
        }
        composeRule.onNode(editor).assert(hasText(draft))
        assertEquals(AndroidAgentPermissionMode.Cautious, runtime.conversationPermissionMode(owner))
        captureScreenshot("android-permission-restored.png")
    }

    private fun verifyWorkerDispatch() {
        val root = File(context.filesDir, "nola-host-e2e-project").let { file ->
            try { file.readText().trim() } finally { file.delete() }
        }
        require(root.endsWith("/workspace/checks") && "/nola-mobile-real-e2e-" in root)
        val copy = com.nola.ui.components.WorkerPairingStrings(context)
        fun enabled(tag: String): SemanticsNodeInteraction {
            composeRule.waitUntil(20_000) {
                composeRule.onAllNodes(hasTestTag(tag) and isEnabled()).fetchSemanticsNodes().size == 1
            }
            return composeRule.onNodeWithTag(tag)
        }
        fun open() {
            enabled("chat.verify.nodes.indicator").performProductClick()
            enabled("worker.task.open").performScrollTo().performProductClick()
            enabled("worker.task.command").assertIsDisplayed()
        }
        open()
        val command = "cat sample.txt"
        enabled("worker.task.command").performTextReplacement(command)
        enabled("worker.task.content").performScrollToNode(hasTestTag("worker.task.project"))
        enabled("worker.task.project").performScrollTo().performProductClick()
        composeRule.onNodeWithTag("host.sheet.chooseConversation").assertDoesNotExist()
        enabled("host.sheet.custom_path_toggle").performProductClick()
        enabled("host.sheet.custom_path_input").performProductClick().performTextReplacement(root)
        val applyPath = enabled("host.sheet.custom_path_apply")
        composeRule.waitUntil(10_000) {
            val button = applyPath.fetchSemanticsNode()
            button.size.height > 0 && button.boundsInRoot.height >= button.size.height - 1
        }
        captureScreenshot("android-workspace.png")
        applyPath.assertIsDisplayed().performTouchInput { click() }
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodesWithTag("chat.host.workspace.sheet").fetchSemanticsNodes().isEmpty()
        }
        composeRule.onNodeWithTag("chat.host.workspace.pill").assert(hasText("checks", substring = true))
        open()
        enabled("worker.task.command").assert(hasText(command))
        enabled("worker.task.kind.modelCheck").performProductClick()
        enabled("worker.task.goal").performTextReplacement("Review sample")
        enabled("worker.task.kind.commandCheck").performProductClick()
        enabled("worker.task.command").assert(hasText(command))
        captureScreenshot("android-worker-task.png")
        enabled("worker.task.review").performProductClick()
        enabled("worker.task.send").assertIsDisplayed()
        composeRule.onNodeWithText(root).performScrollTo().assertIsDisplayed()
        composeRule.onNodeWithText(command).performScrollTo().assertIsDisplayed()
        captureScreenshot("android-worker-confirm.png")
        enabled("worker.task.back").performProductClick()
        enabled("worker.task.command").assert(hasText(command))
        enabled("worker.task.review").performProductClick()
        enabled("worker.task.send").performProductClick()
        val runList = enabled("chat.verify.checks")
        composeRule.onNodeWithTag("worker.task.send").assertDoesNotExist()
        composeRule.onNodeWithText(copy("enterCommand")).assertDoesNotExist()
        runList.performScrollToNode(hasText(command))
        enabled("worker.task.results").performScrollTo().performProductClick()
        composeRule.onNode(hasText("Nola mobile checks", substring = true)).performScrollTo().assertIsDisplayed()
        enabled("worker.task.approve").performScrollTo().performProductClick()
        enabled("worker.task.notice").assert(hasText(copy("reviewNote"))).assertIsDisplayed()
        captureScreenshot("android-worker-approval.png")
        enabled("worker.task.dismiss").performProductClick()
        enabled("worker.task.approve").performScrollTo().assertIsDisplayed()
        captureScreenshot("android-worker-result.png")
        enabled("worker.task.approve").performProductClick()
        enabled("worker.task.confirm").performProductClick()
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodesWithText(context.getString(R.string.verify_approved)).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText(context.getString(R.string.common_done)).performProductClick()
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodesWithTag("chat.verify.checks").fetchSemanticsNodes().isEmpty()
        }
    }

    private fun verifyAndroidModelEditing() {
        val app = context.applicationContext
        val runtime = EntryPointAccessors.fromApplication(app, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
        val secure = SecureTokenStore(app)
        val store = MemoryProfileDataStore(app, secure, runtime)
        runBlocking {
            val control = runtime.directoryPreferences
            val initial = control.refresh()
            val custom = control.save(11, initial)
            assertEquals(11, control.settings.value?.days)
            assertTrue(com.nola.data.local.CorePresentationPolicy.archiveChoices(custom.days).contains(11))
            val other = runtime.putProductSetting("conversations.auto_archive_days", """{"schemaVersion":1,"value":0}""", System.currentTimeMillis())
            assertTrue(runCatching { control.save(90, custom) }.isFailure)
            val latest = control.refresh()
            assertEquals(other.revision, latest.revision)
            assertEquals(0, latest.days)
            control.save(initial.days, latest)
            store.saveAutoCompactTriggerPercent(92)
            assertEquals("92", runtime.productSetting("assistant.auto_compact_trigger_percent")?.valueJson)
            store.saveAutoCompactTriggerPercent(com.nola.data.local.CorePresentationPolicy.autoCompactDefault)
        }
        val address = "https://models.example.org/v1"
        val secret = UUID.randomUUID().toString()
        val otherSecret = UUID.randomUUID().toString()
        fun profile(id: String) = store.configuredApiModelProfiles().single { it.id == id }
        fun target(row: CanonicalModelProfile) = ModelProfileTarget(row.id, row.revision)
        fun ref(row: CanonicalModelProfile) =
            Json.parseToJsonElement(row.sourceJson).jsonObject.getValue("credentialRef").jsonPrimitive.content
        val first = runBlocking { store.saveAgentLlmConfig(address, secret, "draft-model,shared-model") }
        val shared = store.configuredApiModelProfiles().single { it.modelName == "shared-model" }
        assertEquals(ref(first), ref(shared))
        val second = runBlocking { store.saveAgentLlmConfig(address, otherSecret, first.modelName, "responses") }
        assertTrue(second.id != first.id)
        assertEquals(second.id, store.configuredApiModelProfiles().single { it.selected }.id)
        val updated = profile(first.id)
        val duplicate = runCatching {
            runBlocking { store.saveAgentLlmConfig(address, secret, first.modelName, "responses", target(updated)) }
        }.exceptionOrNull()
        assertTrue(duplicate is DuplicateModelRoute)
        val renamed = runBlocking { store.saveAgentLlmConfig(address, otherSecret, "checks", target = target(updated)) }
        assertEquals(first.id, renamed.id)
        assertTrue(renamed.revision > updated.revision)
        val stale = runCatching {
            runBlocking { store.saveAgentLlmConfig(address, secret, first.modelName, target = target(updated)) }
        }.exceptionOrNull()
        assertTrue(stale is ModelEditConflict)
        assertTrue(runCatching { store.deleteApiModelProfile(target(updated)) }.exceptionOrNull() is ModelEditConflict)
        assertTrue(store.resolveApiProfile(profile(first.id)).second == otherSecret)
        assertTrue(store.resolveApiProfile(profile(shared.id)).second == secret)
        store.deleteApiModelProfile(target(profile(shared.id)))
        assertTrue(secure.readModelAccountSecret(ref(first)) == null)
        assertTrue(store.resolveApiProfile(profile(second.id)).second == otherSecret)

        lateinit var models: com.nola.ui.screen.models.ModelsViewModel
        lateinit var otherEditor: com.nola.ui.screen.models.ModelsViewModel
        val localRouting = runtime.subagentRoutingConfig()
        composeRule.activityRule.scenario.onActivity { activity ->
            activity.setContent {
                val viewModel = androidx.hilt.navigation.compose.hiltViewModel<com.nola.ui.screen.models.ModelsViewModel>()
                val secondEditor = androidx.hilt.navigation.compose.hiltViewModel<com.nola.ui.screen.models.ModelsViewModel>(key = "paired-editor")
                androidx.compose.runtime.LaunchedEffect(Unit) {
                    models = viewModel
                    otherEditor = secondEditor
                    viewModel.loadModels()
                }
                NolaTheme {
                    androidx.compose.material3.Surface(modifier = Modifier.fillMaxSize()) {
                        com.nola.ui.screen.models.ModelsScreen(viewModel = viewModel)
                    }
                }
            }
        }
        fun waitFor(tag: String): SemanticsNodeInteraction {
            composeRule.waitUntil(20_000) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().size == 1 }
            return composeRule.onNodeWithTag(tag)
        }
        waitFor("models.row.menu." + renamed.id).performProductScrollTo().performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.intelligence_edit)).performProductClick()
        waitFor("model.setup.endpoint").performProductScrollTo().performTextReplacement("https://review.example.org/v1")
        waitFor("model.setup.keyCleared")
        composeRule.mainClock.advanceTimeBy(500)
        composeRule.waitForIdle()
        waitFor("model.setup.keyCleared").assertIsDisplayed()
        captureScreenshot("android-model-key-cleared.png")
        waitFor("model.setup.modelID").performProductScrollTo().performTextReplacement("release-checks")
        waitFor("model.setup.save").assertIsDisplayed().assert(isEnabled()).performProductClick()
        composeRule.waitUntil(15_000) {
            models.uiState.value.run { !savingEndpoint && editingApiConfig == null && selectedModelId == first.id }
        }
        val final = profile(first.id)
        assertEquals("release-checks", final.modelName)
        assertEquals(final.modelName, final.displayName)
        assertEquals("https://review.example.org/v1", Json.parseToJsonElement(final.sourceJson).jsonObject.getValue("baseURL").jsonPrimitive.content)
        assertTrue(store.resolveApiProfile(final).second.isBlank())
        assertTrue(secure.readModelAccountSecret(ref(renamed)) == null)
        assertTrue(store.resolveApiProfile(profile(second.id)).second == otherSecret)
        waitFor("models.row." + first.id).performProductScrollTo().assertIsDisplayed()
        composeRule.mainClock.advanceTimeBy(500)
        captureScreenshot("android-model-committed.png")
        composeRule.waitUntil(15_000) { models.uiState.value.run { activeHostOnline && subagentRoutingLoaded } }
        assertTrue(models.uiState.value.subagentRoutingUsesHost)
        assertTrue(com.nola.ui.screen.models.buildSubagentRoutingModelOptions(models.uiState.value).none { it.value == first.id })
        val original = models.uiState.value.subagentRouting
        val prior = original.fastModel
        val fast = if (prior == "android-fast-check") null else "android-fast-check"
        val strong = if (original.strongModel == "paired-strong-check") null else "paired-strong-check"
        composeRule.waitUntil(15_000) { otherEditor.uiState.value.run { activeHostOnline && subagentRoutingLoaded } }
        composeRule.runOnUiThread { otherEditor.setStrongModel(strong) }
        composeRule.waitUntil(15_000) { !otherEditor.uiState.value.subagentRoutingSaving }
        assertEquals(original.copy(strongModel = strong), otherEditor.uiState.value.subagentRouting)
        composeRule.runOnUiThread { models.setFastModel(fast) }
        composeRule.waitUntil(15_000) { !models.uiState.value.subagentRoutingSaving }
        assertEquals(null, models.uiState.value.subagentRoutingError)
        assertEquals(original.copy(strongModel = strong, fastModel = fast), models.uiState.value.subagentRouting)
        composeRule.runOnUiThread { models.reloadSubagentRouting() }
        composeRule.waitUntil(15_000) { models.uiState.value.run { !isLoading && !subagentRoutingSaving && subagentRouting.fastModel == fast } }
        assertEquals(localRouting, runtime.subagentRoutingConfig())
        assertEquals(strong, models.uiState.value.subagentRouting.strongModel)
        composeRule.runOnUiThread { models.setFastModel(prior) }
        composeRule.waitUntil(15_000) { !models.uiState.value.subagentRoutingSaving }
        composeRule.runOnUiThread { models.setStrongModel(original.strongModel) }
        composeRule.waitUntil(15_000) { !models.uiState.value.subagentRoutingSaving }
        assertEquals(null, models.uiState.value.subagentRoutingError)
        assertEquals(original, models.uiState.value.subagentRouting)
        // Read the host again from the other editor. A refresh that raced the
        // saves must not reapply the previous strong model in either editor.
        composeRule.runOnUiThread { otherEditor.loadModels() }
        composeRule.waitUntil(15_000) {
            otherEditor.uiState.value.run { !isLoading && activeHostOnline && subagentRoutingLoaded && subagentRouting == original }
        }
        assertEquals(original, models.uiState.value.subagentRouting)
        assertEquals(localRouting, runtime.subagentRoutingConfig())
    }

    @Test
    fun pairedHostOfflineKeepsDeviceRouting() {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("The paired disposable Host must be disconnected", args.getString("offlineHost") == "true")
        requireIsolatedProductTestUser(context)
        val runtime = EntryPointAccessors.fromApplication(
            context.applicationContext, HistoricalPartRuntimeEntryPoint::class.java
        ).applicationRuntime()
        val localRouting = runtime.subagentRoutingConfig()
        lateinit var models: com.nola.ui.screen.models.ModelsViewModel
        composeRule.activityRule.scenario.onActivity { activity ->
            activity.setContent {
                val viewModel = androidx.hilt.navigation.compose.hiltViewModel<com.nola.ui.screen.models.ModelsViewModel>()
                androidx.compose.runtime.LaunchedEffect(Unit) { models = viewModel }
                NolaTheme {
                    androidx.compose.material3.Surface(modifier = Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
                        com.nola.ui.screen.settings.SettingsScreen()
                    }
                }
            }
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText(context.getString(R.string.settings_general)).performProductScrollTo().performProductClick()
        val toggle = "models.subagent_routing.toggle"
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodesWithTag(toggle).fetchSemanticsNodes().size == 1 &&
                models.uiState.value.run { hasLoaded && !isLoading && subagentRoutingError != null }
        }
        val state = models.uiState.value
        assertTrue(state.subagentRoutingUsesHost && !state.activeHostOnline && !state.subagentRoutingLoaded)
        assertTrue(com.nola.ui.screen.models.buildSubagentRoutingModelOptions(state).isEmpty())
        val owner = state.savedWebHosts.first { it.id == state.activeWebHostId }.displayName
            .ifBlank { context.getString(R.string.models_web_host) }
        composeRule.onNodeWithTag(toggle).performProductScrollTo().assert(hasText(owner, substring = true))
            .assert(hasText(context.getString(R.string.host_status_offline), substring = true)).performProductClick()
        val offline = context.getString(R.string.models_subagent_routing_offline)
        composeRule.onNodeWithText(offline).performProductScrollTo().assertIsDisplayed()
        composeRule.onNodeWithTag("models.subagent_routing.retry").performProductScrollTo().performProductClick()
        composeRule.waitUntil(15_000) { models.uiState.value.run { !isLoading && !subagentRoutingLoaded && subagentRoutingError == offline } }
        composeRule.onNodeWithTag("models.subagent_routing.fast").assertDoesNotExist()
        composeRule.onNodeWithText(offline).performProductScrollTo().assertIsDisplayed()
        captureScreenshot("android-routing-offline.png")
        assertEquals(localRouting, runtime.subagentRoutingConfig())

        // Only disconnecting the paired fixture explicitly returns ownership to the device.
        composeRule.runOnUiThread { models.disconnectWebHost() }
        composeRule.waitUntil(20_000) { models.uiState.value.run { !subagentRoutingUsesHost && subagentRoutingLoaded } }
        composeRule.onNodeWithTag("models.subagent_routing.strong").performProductScrollTo().assertIsDisplayed()
        captureScreenshot("android-routing-device.png")
        runtime.saveSubagentRoutingConfig(localRouting.copy(strongModel = "device-strong"))
        composeRule.runOnUiThread { models.setFastModel("device-fast") }
        composeRule.waitUntil(15_000) { !models.uiState.value.subagentRoutingSaving }
        assertEquals(localRouting.copy(fastModel = "device-fast", strongModel = "device-strong"), runtime.subagentRoutingConfig())
        runtime.saveSubagentRoutingConfig(localRouting)
    }

    private fun verifyEmbeddedGoalScheduling() {
        val runtime = EntryPointAccessors.fromApplication(
            context.applicationContext, HistoricalPartRuntimeEntryPoint::class.java
        ).applicationRuntime()
        val id = UUID.randomUUID().toString()
        val now = System.currentTimeMillis()
        runtime.createConversation(id, "核对发布计划", now, now, null)
        val repository = com.nola.data.repository.ConversationProgressRepository(runtime)
        fun step(action: String, observed: com.nola.data.repository.GoalControlObservation? = null) {
            val start = action == "start"
            val input = com.nola.data.local.remoteGoalControlInput(
                UUID.randomUUID().toString(), action, observed?.goalId, observed?.controlToken,
                if (start) "Release checklist · 核对变更并整理多平台发布说明" else "",
                if (start) listOf("仅查看本机资料", "保留所有未完成的草稿") else emptyList()
            )
            runtime.submitMutation(buildJsonObject {
                put("type", "step_goal")
                put("conversation_id", id)
                put("host_available", false)
                put("control", input)
            })
        }
        step("start")
        step("pause", repository.load(id).goalControl)
        assertEquals("paused", repository.load(id).status)
        composeRule.activityRule.scenario.onActivity { activity ->
            activity.setContent {
                val viewModel = androidx.hilt.navigation.compose.hiltViewModel<com.nola.ui.screen.chat.ChatViewModel>()
                val state by viewModel.uiState.collectAsState()
                androidx.compose.runtime.LaunchedEffect(id) { viewModel.loadConversation(id) }
                NolaTheme {
                    if (state.conversationId == id) {
                        androidx.compose.material3.Surface(modifier = Modifier.fillMaxSize()) {
                            com.nola.ui.screen.chat.ConversationProgressPanel(
                                sessionTitle = "核对发布计划", state = state, load = viewModel::loadConversationProgress,
                                pendingControl = viewModel::pendingGoalControl, submitControl = viewModel::submitGoalControl,
                                discardControl = viewModel::discardPendingGoalControl, onClose = { activity.finish() },
                            )
                        }
                    }
                }
            }
        }
        fun waitFor(tag: String): SemanticsNodeInteraction {
            composeRule.waitUntil(20_000) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().size == 1 }
            return composeRule.onNodeWithTag(tag)
        }
        val schedule = waitFor("goal.schedule")
        schedule.performProductScrollTo().assertIsDisplayed()
        captureScreenshot("android-goal-inspector.png")
        schedule.performProductClick()
        waitFor("schedule-date").assertIsDisplayed()
        waitFor("schedule-time").assertIsDisplayed()
        val confirm = waitFor("goal.schedule.confirm")
        captureScreenshot("android-goal-schedule.png")
        confirm.performProductClick()
        composeRule.waitUntil(15_000) { repository.load(id).status == "scheduled" }
        assertTrue(requireNotNull(repository.load(id).nextWakeAtEpochMs) > System.currentTimeMillis())
    }

    private fun verifyUnsentWorkspaceSelection(draft: String) {
        fun chooseAndReturn(tag: String) {
            composeRule.onNodeWithTag(tag).performScrollTo().assertIsDisplayed().performProductClick()
            composeRule.onNodeWithTag("chat.conversations.cancelSelection").assertIsDisplayed().performProductClick()
            composeRule.onNodeWithTag("chat.composer.input").assert(hasText(draft))
            composeRule.onNodeWithTag("chat.composer.runtime.pill").assertIsDisplayed()
        }

        composeRule.onNodeWithTag("worker.task.open").assertDoesNotExist()
        chooseAndReturn("worker.task.chooseConversation")
        composeRule.onNodeWithTag("chat.host.workspace.pill").performProductClick()
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodesWithText(context.getString(R.string.host_workspace_browse))
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("host.sheet.custom_path_toggle").assertDoesNotExist()
        composeRule.onNodeWithText(context.getString(R.string.host_workspace_use_current)).assertDoesNotExist()
        composeRule.onNodeWithText(context.getString(R.string.host_workspace_use_default)).assertDoesNotExist()
        composeRule.onNodeWithTag("host.sheet.chooseConversation").assertIsDisplayed()
        captureScreenshot("android-workspace-choose.png")
        composeRule.onNodeWithTag("host.sheet.tab.models").performProductClick()
        composeRule.onNodeWithTag("host.sheet.chooseConversation").assertDoesNotExist()
        composeRule.onNodeWithTag("host.sheet.tab.directory").performProductClick()
        chooseAndReturn("host.sheet.chooseConversation")
        composeRule.onNodeWithTag("chat.verify.nodes.indicator").performProductClick()
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodesWithTag("worker.pair.open").fetchSemanticsNodes().size == 1
        }
    }

    private fun verifyChatHostRoundTrip(origin: String, token: String) {
        waitForWorkspaceReady()
        composeRule.onNodeWithTag("chat.conversations.new").performProductClick()
        val draft = "NAV_OWNER_123"
        val editableComposer = hasTestTag("chat.composer.input") and isEnabled()
        composeRule.waitUntil(10_000) { composeRule.onAllNodes(editableComposer).fetchSemanticsNodes().size == 1 }
        composeRule.onNode(editableComposer).performProductClick()
        composeRule.onNode(editableComposer).performTextReplacement("/help")
        // Phones keep the command menu closed. The command itself lists everything.
        composeRule.onNodeWithTag("chat.command.help").assertDoesNotExist()
        captureScreenshot("android-composer-command.png")
        composeRule.onNode(hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()).performProductClick()
        composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag("chat.command.result.close").fetchSemanticsNodes().isNotEmpty() }
        captureScreenshot("android-composer-help.png")
        composeRule.onNodeWithTag("chat.command.result.close").performProductClick()
        composeRule.onNode(editableComposer).performTextReplacement("/stop other")
        composeRule.onNode(hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()).performProductClick()
        composeRule.onNode(editableComposer).assert(hasText("/stop other"))
        composeRule.onNode(editableComposer).performTextReplacement(draft)
        val picker = composeRule.onNodeWithTag("chat.modelPicker")
        picker.performProductClick()
        composeRule.onNodeWithTag("chat.modelPicker.manageHost").performProductClick()
        composeRule.onNodeWithTag("models.connection.host").performProductClick()
        composeRule.onNodeWithTag("models.host.url").performProductScrollTo().performTextReplacement(origin)
        val tokenField = composeRule.onNodeWithTag("models.host.token")
        tokenField.performTextReplacement("invalid-audit-token")
        val verify = composeRule.onNodeWithText(context.getString(R.string.models_save_and_verify))
        verify.performProductClick()
        composeRule.waitUntil(35_000) { composeRule.onAllNodesWithTag("models.host.feedback").fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithTag("models.host.feedback").assert(hasText(context.getString(R.string.models_error_host_unauthorized)))
        captureScreenshot("android-host-rejected.png")
        composeRule.onNodeWithTag("models.host.url").assert(hasText(origin))
        tokenField.performTextReplacement(token)
        // Retry from the software keyboard while the rejection message collapses.
        verify.assert(isEnabled())
        tokenField.performImeAction()
        composeRule.waitUntil(45_000) {
            composeRule.onAllNodesWithTag("models.host.heading").fetchSemanticsNodes().isEmpty() &&
                composeRule.onAllNodesWithTag("models.web_host.disconnect").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNode(hasText(context.getString(R.string.host_status_online), substring = true) and
            hasAnyAncestor(hasTestTag("models.host.overview"))).assertIsDisplayed()
        captureScreenshot("android-host-verified.png")
        composeRule.onNodeWithContentDescription(context.getString(R.string.common_back)).performProductClick()
        composeRule.onNodeWithTag("chat.composer.input").assert(hasText(draft))
        picker.performProductClick()
        // The unconfigured conversation also offers this action behind the menu.
        composeRule.onNode(hasText(context.getString(R.string.chat_add_model_cta)) and hasAnyAncestor(isPopup()))
            .performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.models_service_tab)).assertIsSelected()
        composeRule.onNodeWithContentDescription(context.getString(R.string.common_back)).performProductClick()
        composeRule.onNodeWithTag("chat.composer.input").assert(hasText(draft))
        captureScreenshot("android-chat-returned.png")
        picker.performProductClick()
        // Paired hosts display their default model or the conversation override.
        composeRule.onNodeWithTag("chat.modelPicker.webHost").performProductClick()
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodesWithTag("chat.verify.nodes.indicator").fetchSemanticsNodes().isNotEmpty()
        }
        picker.assertIsDisplayed().performProductClick()
        composeRule.onNodeWithTag("chat.modelPicker.webHost").assertIsSelected()
        composeRule.onNodeWithTag("chat.host.model.pill").assertIsDisplayed()
        composeRule.onNodeWithTag("chat.modelPicker.webHost").performProductClick()
        composeRule.onNodeWithTag("chat.verify.nodes.indicator").performProductClick()
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodesWithTag("chat.verify.host").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("chat.verify.host").assertIsDisplayed()
        composeRule.onNodeWithText(context.getString(R.string.verify_title)).assertIsDisplayed()
        val computerStatus = hasTestTag("chat.host.status.pill")
        composeRule.onNode(computerStatus and hasText(context.getString(R.string.host_status_offline), substring = true))
            .assertDoesNotExist()
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodes(computerStatus and hasText(context.getString(R.string.host_status_online), substring = true))
                .fetchSemanticsNodes().size == 1
        }
        captureScreenshot("android-host-checks.png")
        if (InstrumentationRegistry.getArguments().getString("isolatedAvdRunId") != null &&
            origin.startsWith("http://127.0.0.1:")) {
            if (InstrumentationRegistry.getArguments().getString("testHostExpectedReply") == null) {
                verifyUnsentWorkspaceSelection(draft)
            }
            val worker = com.nola.ui.components.WorkerPairingStrings(context)
            composeRule.onNodeWithTag("worker.pair.open").performScrollTo().performProductClick()
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodes(hasTestTag("worker.pair.issue") and isEnabled()).fetchSemanticsNodes().isNotEmpty()
            }
            composeRule.onNodeWithText(worker("deviceSetup")).assertIsDisplayed()
            composeRule.onNodeWithTag("worker.pair.option.linux").performProductClick()
            composeRule.onNodeWithText(worker("pairGuideLinux")).performScrollTo().assertIsDisplayed()
            composeRule.onNodeWithTag("worker.pair.option.windows").performScrollTo().performProductClick()
            composeRule.onNodeWithText(worker("pairGuideWindows")).performScrollTo().assertIsDisplayed()
            captureScreenshot("android-worker-pairing.png")
            composeRule.onNodeWithTag("worker.pair.issue").performScrollTo().performProductClick()
            composeRule.waitUntil(20_000) {
                composeRule.onAllNodesWithTag("worker.pair.code").fetchSemanticsNodes().isNotEmpty()
            }
            composeRule.onNodeWithTag("worker.pair.content").performScrollToNode(hasTestTag("worker.pair.revoke"))
            composeRule.onNodeWithTag("worker.pair.revoke").performScrollTo().assert(isEnabled()).performProductClick()
            composeRule.waitUntil(5_000) {
                composeRule.onAllNodesWithTag("worker.pair.confirmRevoke").fetchSemanticsNodes().size == 1
            }
            composeRule.onNodeWithTag("worker.pair.confirmRevoke").performProductClick()
            composeRule.waitUntil(15_000) {
                composeRule.onAllNodes(hasTestTag("worker.pair.issue") and isEnabled()).fetchSemanticsNodes().isNotEmpty() &&
                    composeRule.onAllNodesWithTag("worker.pair.code").fetchSemanticsNodes().isEmpty()
            }
            composeRule.onNodeWithTag("worker.pair.done").performProductClick()
        }
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodes(hasTestTag("chat.verify.refresh") and isEnabled()).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("chat.verify.refresh").performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.common_done)).performProductClick()
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodesWithTag("chat.verify.checks").fetchSemanticsNodes().isEmpty()
        }
        composeRule.onNodeWithTag("chat.composer.input").assert(hasText(draft))
        openConversationAccessMenu()
        composeRule.onNodeWithText(context.getString(R.string.chat_access_host)).assertIsDisplayed()
        val manageHost = composeRule.onNodeWithTag("chat.access.manageHost")
        manageHost
            .assert(hasText(context.getString(R.string.chat_manage_host_connection)))
            .assertIsDisplayed()
        captureScreenshot("android-access-host.png")
        manageHost.performProductClick()
        composeRule.onNodeWithTag("models.connection.host").assertIsDisplayed()
        composeRule.onNodeWithContentDescription(context.getString(R.string.common_back)).performProductClick()
        composeRule.onNodeWithTag("chat.composer.input").assert(hasText(draft))
        InstrumentationRegistry.getArguments().getString("testHostExpectedReply")?.let { expected ->
            val prompt = InstrumentationRegistry.getArguments().getString("testHostPrompt")
                ?: "Calculate 479 times 59. Reply with just the integer."
            composeRule.onNodeWithTag("chat.composer.input").performTextReplacement(prompt)
            composeRule.onNode(hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()).performProductClick()
            val reasoning = InstrumentationRegistry.getArguments().getString("testHostReasoning")
            awaitRealReply(expected, expectUninterruptedHost = true,
                expectReasoning = reasoning == "true" || reasoning == "manual", keepReasoningOpen = reasoning == "manual",
                expectedPreamble = InstrumentationRegistry.getArguments().getString("testHostProgressText"))
            captureScreenshot("android-host-model-reply.png")
            if (InstrumentationRegistry.getArguments().getString("testHostGithubSkill") == "true") {
                composeRule.onNodeWithTag("chat.conversation.back").performProductClick()
                val rows = androidx.compose.ui.test.SemanticsMatcher("conversation row") {
                    it.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("chat.conversation.") == true
                }
                val owner = composeRule.onAllNodes(rows).fetchSemanticsNodes().single()
                    .config[SemanticsProperties.TestTag]
                selectTab(R.string.tab_settings)
                composeRule.onNodeWithText(context.getString(R.string.settings_capabilities), useUnmergedTree = true)
                    .performProductScrollTo().performProductClick()
                composeRule.onNodeWithTag("intelligence.skills.actions").performProductClick()
                composeRule.onNodeWithTag("intelligence.skills.github.open").performProductClick()
                composeRule.onNodeWithTag("skill.github.direct.source")
                    .performTextReplacement("https://github.com/anthropics/skills/blob/main/skills/brand-guidelines/SKILL.md")
                composeRule.onNodeWithTag("skill.github.direct.install").performProductScrollTo().performProductClick()
                composeRule.waitUntil(60_000) {
                    composeRule.onAllNodesWithTag("skill.github.success").fetchSemanticsNodes().isNotEmpty()
                }
                captureScreenshot("android-host-skill-installed.png")
                composeRule.onNodeWithText(context.getString(R.string.common_close)).performProductClick()
                selectTab(R.string.tab_chat)
                composeRule.onNodeWithTag(owner).performProductScrollTo().performProductClick()
                composeRule.waitUntil(15_000) { composeRule.onAllNodes(editableComposer).fetchSemanticsNodes().size == 1 }
                composeRule.onNode(editableComposer).performProductInput(
                    "On the paired Host, load the installed brand-guidelines Skill using the skill_load tool. " +
                        "Give me its exact orange accent hex value, just as written in the installed instructions."
                )
                val send = hasContentDescription(context.getString(R.string.chat_send)) and isEnabled()
                composeRule.waitUntil(15_000) { composeRule.onAllNodes(send).fetchSemanticsNodes().size == 1 }
                composeRule.onNode(send).performProductClick()
                awaitRealReply("#d97757", expectUninterruptedHost = true)
                captureScreenshot("android-host-skill-invoked.png")
            }
        }
    }

    @Test
    fun testHostToolRetryDisclosure() {
        requireIsolatedProductTestUser(context)
        val attempt = HostAgentToolEvent(id = "attempt", toolName = "bash", status = "error",
            argsPreview = "git status", resultSummary = "exit 128", detailPreview = "fatal: not a git repository")
        val events = mutableStateOf(listOf(attempt))
        composeRule.activityRule.scenario.onActivity { activity ->
            activity.setContent {
                NolaTheme {
                    androidx.compose.material3.Surface(Modifier.fillMaxSize()) {
                        Box(Modifier.statusBarsPadding().padding(16.dp)) { HostToolTimeline(events.value) }
                    }
                }
            }
        }
        val toggle = composeRule.onNodeWithTag("chat.tool.activity")
        val failed = composeRule.onNodeWithText(context.getString(R.string.chat_host_tool_status_failed))
        composeRule.onNodeWithText(context.getString(R.string.chat_tool_activity_failed_format, 1)).assertDoesNotExist()
        composeRule.onNodeWithText(context.getString(R.string.chat_steps_count, 1)).assertIsDisplayed()
        failed.assertDoesNotExist()
        toggle.performProductClick()
        failed.assertIsDisplayed()
        toggle.performProductClick()
        composeRule.waitForIdle()
        failed.assertDoesNotExist()

        composeRule.runOnIdle { events.value += attempt.copy(id = "retry", status = "done",
            resultSummary = "exit 0", detailPreview = "On branch main") }
        composeRule.onNodeWithText(context.getString(R.string.chat_steps_count, 2)).assertIsDisplayed()
        failed.assertDoesNotExist()
        captureScreenshot("android-tools-recovered-collapsed.png")
        toggle.performProductClick()
        failed.assertIsDisplayed()
        composeRule.onNodeWithText(context.getString(R.string.chat_host_tool_status_succeeded)).assertIsDisplayed()
        captureScreenshot("android-tools-recovered-expanded.png")
        failed.performProductClick()
        composeRule.onNodeWithText("fatal: not a git repository").assertIsDisplayed()
        composeRule.onNodeWithText(context.getString(R.string.chat_host_tool_parameters)).performProductClick()
        composeRule.onNodeWithText("git status").assertIsDisplayed()
        composeRule.onNodeWithText(context.getString(R.string.chat_host_tool_result)).performProductClick()
        composeRule.onNodeWithText(context.getString(R.string.chat_host_tool_status_succeeded)).performProductClick()
        composeRule.onNodeWithText("On branch main").assertIsDisplayed()
        captureScreenshot("android-tool-detail.png")
    }

    @Test
    fun testBoundedThinkingViewportAndInlineResourcesInspectorPreview() {
        val sandbox = File(context.cacheDir, "nola-compose-geometry-${System.nanoTime()}").apply { mkdirs() }
        try {
            // 1. Bounded Thinking Viewport Geometry (180+ lines of live CJK + English reasoning)
            val longLiveReasoning = (1..180).joinToString("\n") { idx ->
                "第 $idx 步 / Step $idx: 验证移动端思考块高度上限与横向不溢出约束。"
            }
            val previousAutoAdvance = composeRule.mainClock.autoAdvance
            composeRule.mainClock.autoAdvance = false
            try {
                composeRule.activityRule.scenario.onActivity { activity ->
                    activity.setContent {
                        NolaTheme {
                            Column(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .padding(12.dp)
                                    .testTag("geometry.thinking.root"),
                            ) {
                                ThinkingBlock(
                                    thinking = longLiveReasoning,
                                    finished = false,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        }
                    }
                }
                composeRule.mainClock.advanceTimeBy(250)

                val rootBounds = composeRule.onNodeWithTag("geometry.thinking.root").getUnclippedBoundsInRoot()
                val thinkingNode = composeRule.onNodeWithTag("assistant.reasoning.block")
                thinkingNode.assertIsDisplayed()
                val thinkingBounds = thinkingNode.getUnclippedBoundsInRoot()

                assertTrue(
                    "Root container must have positive width, got ${rootBounds.width}",
                    rootBounds.width > 200.dp,
                )
                assertTrue(
                    "Live streaming thinking card must have non-zero height, got ${thinkingBounds.height}",
                    thinkingBounds.height > 40.dp,
                )
                assertTrue(
                    "Live streaming thinking card with 180 lines must remain strictly bounded <= 260.dp, got ${thinkingBounds.height}",
                    thinkingBounds.height <= 260.dp,
                )
                assertTrue(
                    "Thinking card must not overflow left boundary (${thinkingBounds.left} vs ${rootBounds.left})",
                    thinkingBounds.left >= rootBounds.left - 1.dp,
                )
                assertTrue(
                    "Thinking card must not overflow right boundary (${thinkingBounds.right} vs ${rootBounds.right})",
                    thinkingBounds.right <= rootBounds.right + 1.dp,
                )
                assertTrue(
                    "Live thinking card must display trailing line 180",
                    composeRule.onAllNodesWithText("第 180 步", substring = true, useUnmergedTree = true)
                        .fetchSemanticsNodes().isNotEmpty(),
                )
                val toggle = composeRule.onNodeWithText(context.getString(R.string.chat_thinking))
                captureScreenshot("reasoning-open.png")
                toggle.performClick()
                composeRule.mainClock.advanceTimeBy(100)
                val halfway = thinkingNode.getUnclippedBoundsInRoot().height
                captureScreenshot("reasoning-collapsing.png")
                composeRule.mainClock.advanceTimeBy(240)
                val closed = thinkingNode.getUnclippedBoundsInRoot().height
                assertTrue("Collapse: ${thinkingBounds.height}, $halfway, $closed", halfway > closed && halfway < thinkingBounds.height)
                toggle.performClick()
                composeRule.mainClock.advanceTimeBy(100)
                val opening = thinkingNode.getUnclippedBoundsInRoot().height
                assertTrue("Expansion: $closed, $opening", opening > closed && opening < thinkingBounds.height)
                composeRule.mainClock.advanceTimeBy(240)
                assertEquals(thinkingBounds.height, thinkingNode.getUnclippedBoundsInRoot().height)
            } finally {
                composeRule.mainClock.autoAdvance = previousAutoAdvance
            }

            // 2. Inline Resources Inspector Preview (`inspector.inline.preview`) with real local PNG + UTF-8 CJK code file
            val imageFile = File(sandbox, "diagram_架构.png")
            val bmp = Bitmap.createBitmap(160, 100, Bitmap.Config.ARGB_8888).apply {
                eraseColor(AndroidColor.rgb(42, 118, 210))
            }
            try {
                imageFile.outputStream().use { out ->
                    assertTrue(bmp.compress(Bitmap.CompressFormat.PNG, 100, out))
                }
            } finally {
                bmp.recycle()
            }

            val codeFile = File(sandbox, "analysis_残差.kt")
            val codeText = "// 残差分解模块：S_A = λ · S_B + (一小坨残差)\nfun verifyResidual(): String = \"中文代码预览通过\"\n"
            codeFile.writeText(codeText, Charsets.UTF_8)

            val convId = "conv-inline-inspector-geometry"
            val imageUri = imageFile.toURI().toString()
            val codeUri = codeFile.toURI().toString()
            val attachments = listOf(
                AndroidChatAttachment(
                    name = imageFile.name,
                    typeLabel = "Image",
                    sizeBytes = imageFile.length().toInt(),
                    content = "",
                    extractionLabel = "PNG",
                    contentDigest = "sha256-img",
                    uri = imageUri,
                    mimeType = "image/png",
                ),
                AndroidChatAttachment(
                    name = codeFile.name,
                    typeLabel = "Code",
                    sizeBytes = codeFile.length().toInt(),
                    content = codeText,
                    extractionLabel = "UTF-8",
                    contentDigest = "sha256-kt",
                    uri = codeUri,
                    mimeType = "text/x-kotlin",
                ),
            )
            // The same file should be a name-only chip while drafting. Its
            // contents are visible only after opening the preview below.
            composeRule.activityRule.scenario.onActivity { activity ->
                activity.setContent {
                    NolaTheme {
                        var question by remember { mutableStateOf("") }
                        Box(Modifier.fillMaxSize(), contentAlignment = androidx.compose.ui.Alignment.Center) {
                            com.nola.ui.screen.chat.ChatComposerBar(
                                inputText = question, modelControl = {}, onInputChange = { question = it },
                                attachments = listOf(attachments.last()), attachmentMessage = null,
                                isImportingAttachments = false, enabled = true, isGenerating = false,
                                draftWritable = true, onAttach = {}, onPasteAttachments = { false },
                                onRemoveAttachment = {}, onSendOrStop = {},
                            )
                        }
                    }
                }
            }
            val question = "请检查这个文件"
            val input = composeRule.onNodeWithTag("chat.composer.input")
            input.performTextInput(question)
            composeRule.onNodeWithText(question).assertIsDisplayed()
            composeRule.onNodeWithText(codeFile.name).assertIsDisplayed()
            for (detail in listOf("UTF-8", "残差分解模块", attachments.last().sizeLabel)) {
                composeRule.onNodeWithText(detail, substring = true, useUnmergedTree = true).assertDoesNotExist()
            }
            captureScreenshot("attachment-draft.png")

            val uiState = ChatUiState(
                conversationId = convId,
                messages = listOf(
                    ConversationMessage(
                        id = "msg-attachments-1",
                        conversationId = convId,
                        role = ChatRole.user,
                        text = "请在内嵌预览面板查看附件",
                        meta = attachmentMessageMeta("请在内嵌预览面板查看附件", attachments),
                    ),
                ),
            )
            val initialImagePreview = AndroidInlinePreviewRequest(
                uri = imageUri,
                mimeType = "image/png",
                title = imageFile.name,
            )

            composeRule.activityRule.scenario.onActivity { activity ->
                activity.setContent {
                    NolaTheme {
                        var activePreview by remember { mutableStateOf<AndroidInlinePreviewRequest?>(initialImagePreview) }
                        Box(Modifier.fillMaxSize().testTag("geometry.inspector.root")) {
                            ConversationResourcesPanel(
                                state = uiState,
                                onClose = {},
                                selectedPreview = activePreview,
                                onSelectPreview = { activePreview = it },
                            )
                        }
                    }
                }
            }
            composeRule.waitForIdle()

            // Verify PNG inline preview renders with valid bounded geometry and zero horizontal clipping
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodesWithTag("inspector.inline.preview").fetchSemanticsNodes().isNotEmpty()
            }
            val inspectorRootBounds = composeRule.onNodeWithTag("geometry.inspector.root").getUnclippedBoundsInRoot()
            val pngPreviewNode = composeRule.onNodeWithTag("inspector.inline.preview")
            pngPreviewNode.assertIsDisplayed()
            val pngPreviewBounds = pngPreviewNode.getUnclippedBoundsInRoot()
            assertTrue(
                "Inline preview width must be > 200.dp, got ${pngPreviewBounds.width}",
                pngPreviewBounds.width > 200.dp,
            )
            assertTrue(
                "Inline preview height must be > 120.dp, got ${pngPreviewBounds.height}",
                pngPreviewBounds.height > 120.dp,
            )
            assertTrue(
                "Inline preview must fit container width without horizontal clipping (${pngPreviewBounds.right} vs ${inspectorRootBounds.right})",
                pngPreviewBounds.left >= inspectorRootBounds.left - 1.dp &&
                    pngPreviewBounds.right <= inspectorRootBounds.right + 1.dp,
            )

            // Dismissing inline preview via back button returns cleanly to resources list without external chooser
            val backDesc = context.getString(R.string.common_back)
            composeRule.onNodeWithContentDescription(backDesc).performProductClick()
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodesWithTag("inspector.inline.preview").fetchSemanticsNodes().isEmpty() &&
                    composeRule.onAllNodesWithTag("inspector.resources.list").fetchSemanticsNodes().isNotEmpty()
            }
            composeRule.onNodeWithTag("inspector.resources.list").assertIsDisplayed()

            // Tapping the UTF-8 CJK code file opens inline preview directly inside Resources inspector
            composeRule.onNodeWithText(codeFile.name).assertIsDisplayed().performProductClick()
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodesWithTag("inspector.inline.preview").fetchSemanticsNodes().isNotEmpty() &&
                    composeRule.onAllNodesWithText("残差分解模块", substring = true, useUnmergedTree = true)
                        .fetchSemanticsNodes().isNotEmpty()
            }
            val codePreviewBounds = composeRule.onNodeWithTag("inspector.inline.preview").getUnclippedBoundsInRoot()
            assertTrue("Code inline preview width must be > 200.dp", codePreviewBounds.width > 200.dp)
            assertTrue("Code inline preview height must be > 120.dp", codePreviewBounds.height > 120.dp)
            assertTrue(
                "Code inline preview must not clip horizontally (${codePreviewBounds.right} vs ${inspectorRootBounds.right})",
                codePreviewBounds.right <= inspectorRootBounds.right + 1.dp,
            )

            // Back button dismisses code preview back to resources list again
            composeRule.onNodeWithContentDescription(backDesc).performProductClick()
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodesWithTag("inspector.inline.preview").fetchSemanticsNodes().isEmpty() &&
                    composeRule.onAllNodesWithTag("inspector.resources.list").fetchSemanticsNodes().isNotEmpty()
            }
        } finally {
            sandbox.deleteRecursively()
        }
    }

    private fun seedAutomationHistory() {
        requireIsolatedProductTestUser(context)
        val now = System.currentTimeMillis()
        val file = AndroidApplicationRuntime.defaultDatabaseFile(context)
        val ids = listOf("automation:nightly:conversation", "auto-web-review")
        AndroidApplicationRuntime(context, file).use { runtime ->
            ids.forEach { id -> runtime.createConversation(id, "Release recap", now, now, null) }
            check(runtime.listConversations().none { it.id in ids })
        }
        SQLiteDatabase.openDatabase(
            file.path, null, SQLiteDatabase.OPEN_READWRITE or SQLiteDatabase.ENABLE_WRITE_AHEAD_LOGGING,
            { error("Cannot open isolated run history") },
        ).use { db ->
            db.beginTransaction()
            try {
                ids.forEachIndexed { index, id ->
                    val title = "Release recap " + index
                    val result = "Weekly report " + index
                    val run = "release-review-" + index
                    db.execSQL("""
                        INSERT INTO events(scope,seq,kind,payload_json,created_at_ms) VALUES
                        (?,1,'user_message',json_object('id','request','content','Review this release'),?),
                        (?,2,'assistant_message',json_object('id','reply','content',?),?)
                    """.trimIndent(), arrayOf(id, now, id, result, now + 1))
                    db.execSQL("INSERT INTO event_watermarks VALUES (?,1,2)", arrayOf(id))
                    db.execSQL("""
                        INSERT INTO module_records(kind,id,json,updated_at_ms) VALUES
                        ('automation_run',?,json_object('id',?,'conversation_id',?,'title',?,'status','completed','updated_at_ms',?),?)
                    """.trimIndent(), arrayOf(run, run, id, title, now + index, now + index))
                }
                db.setTransactionSuccessful()
            } finally {
                db.endTransaction()
            }
        }
    }

    @Test
    fun manualTaskReadsOnlyItsSelectedDeviceSource() {
        val fixture = loadRealModelFixture()
        assumeTrue("Provide a real tool-capable model for the manual device task",
            fixture != null && InstrumentationRegistry.getArguments().getString("realLlmToolCalls") == "true")
        requireIsolatedProductTestUser(context)
        val app = context.applicationContext
        val runtime = EntryPointAccessors.fromApplication(app, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
        val secure = SecureTokenStore(app)
        val preferences = PreferenceDataStore(app, secure)
        val store = MemoryProfileDataStore(app, secure, runtime)
        val client = io.ktor.client.HttpClient(io.ktor.client.engine.cio.CIO)
        val sources = AndroidDataSourceRepository(store, AndroidDataSourceReader(client))
        val selected = UUID.randomUUID().toString()
        val other = UUID.randomUUID().toString()
        val code = kotlin.random.Random.nextInt(100000, 500000).toString()
        val excluded = kotlin.random.Random.nextInt(500000, 1000000).toString()
        val action = com.nola.data.local.db.entity.ScheduledActionEntity(
            id = UUID.randomUUID().toString(), localUserId = "local", name = "Single report",
            format = "data_source", url = selected, scheduleFrequency = "manual",
            userPrompt = "List sources using data_source_query with {}. If there is exactly one, use that same tool " +
                "with its source_id and return just the six-digit code from the row. Otherwise say UNAVAILABLE.",
        )
        try {
            runBlocking {
                preferences.setOnboardingCompleted()
                preferences.setAgentModeEnabled(true)
                configureRealLanModel(runtime, secure, store, preferences, requireNotNull(fixture))
                for ((id, value) in listOf(selected to code, other to excluded)) {
                    val file = context.getDatabasePath("$id.sqlite")
                    SQLiteDatabase.openOrCreateDatabase(file, null).use { db ->
                        db.execSQL("CREATE TABLE sheet(code TEXT)")
                        db.execSQL("INSERT INTO sheet VALUES(?)", arrayOf(value))
                    }
                    sources.validateAndUpsert(CustomDataSourceConfig(
                        id = id, name = if (id == selected) "Selected report" else "Other report",
                        location = file.absolutePath, kind = UnifiedDataSourceKind.Sqlite, allowCloudContext = true,
                        accessPolicy = DataSourceAccessPolicy.DefaultEnabled,
                    ))
                    check(sources.automationChoices().any { it.id == id && !it.localOnly })
                }
            }
            waitForWorkspaceReady()
            lateinit var tasks: ScheduledActionsViewModel
            composeRule.activityRule.scenario.onActivity { activity ->
                tasks = androidx.lifecycle.ViewModelProvider(activity)[ScheduledActionsViewModel::class.java]
                tasks.save(action)
            }
            composeRule.waitUntil(15_000) {
                tasks.uiState.value.run { savingActionId == null && actions.any { it.id == action.id } }
            }
            val definition = checkNotNull(runtime.loadAutomationDefinition(action.id))
            assertEquals(listOf("personal_data" to "data_source:$selected"), definition.spec.contextRefs)
            composeRule.activityRule.scenario.onActivity { tasks.runNow(action.id) }
            composeRule.waitUntil(120_000) {
                tasks.uiState.value.latestResultsByAction[action.id]?.status?.let { it !in setOf("pending", "running") } == true
            }
            val receipt = checkNotNull(tasks.uiState.value.latestResultsByAction[action.id])
            assertEquals("answered", receipt.status)
            assertEquals(code, receipt.llmSummaryText?.trim())
        } finally {
            client.close()
            runBlocking {
                for (source in sources.sourceMetadata().filter { it.id == selected || it.id == other }) {
                    sources.setEnabled(source.id, false)
                }
            }
        }
    }

    @Test
    fun automationActivityReadsWithoutComposer() {
        try {
            checkAutomationHistory()
            checkAutomationEditor()
        } catch (failure: Throwable) {
            runCatching { captureScreenshot("android-source-failure.png") }
            throw failure
        }
    }

    private fun checkAutomationHistory() {
        waitForWorkspaceReady()
        selectTab(R.string.tab_workbench)
        composeRule.onNodeWithTag("workbench.activity").assertIsSelected()
        fun waitForText(text: String) {
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodes(hasText(text, substring = true)).fetchSemanticsNodes().isNotEmpty()
            }
        }
        for (index in 0..1) {
            val title = "Release recap " + index
            waitForText(title)
            composeRule.onNodeWithText(title).performProductClick()
            val open = context.getString(R.string.activity_run_open)
            waitForText(open)
            captureScreenshot("android-run-detail-" + index + ".png")
            composeRule.waitUntil(5_000) {
                runCatching { composeRule.onNodeWithText(open).assertIsDisplayed() }.isSuccess
            }
            composeRule.onNodeWithText(open).performProductClick()
            waitForText("Weekly report " + index)
            composeRule.onNodeWithTag("activity.run.transcript").assertIsDisplayed()
            check(composeRule.onAllNodesWithTag("chat.composer.input").fetchSemanticsNodes().isEmpty())
            captureScreenshot("android-run-history-" + index + ".png")
            composeRule.onNodeWithText("Release recap").assertIsDisplayed()
            instrumentation.sendKeyDownUpSync(android.view.KeyEvent.KEYCODE_BACK)
            waitForText(title)
        }
    }

    private fun checkAutomationEditor() {
        requireIsolatedProductTestUser(context)
        val app = context.applicationContext
        val runtime = EntryPointAccessors.fromApplication(app, HistoricalPartRuntimeEntryPoint::class.java).applicationRuntime()
        val store = MemoryProfileDataStore(app, SecureTokenStore(app), runtime)
        val client = io.ktor.client.HttpClient(io.ktor.client.engine.cio.CIO)
        try {
            val reader = AndroidDataSourceReader(client)
            val sources = AndroidDataSourceRepository(store, reader)
            val local = CustomDataSourceConfig(
                name = "Release notes", kind = UnifiedDataSourceKind.Sqlite, allowCloudContext = false,
                location = context.getDatabasePath("release-notes.db").absolutePath,
                accessPolicy = DataSourceAccessPolicy.DefaultEnabled,
            )
            SQLiteDatabase.openOrCreateDatabase(local.location, null).use { db ->
                db.execSQL("CREATE TABLE releases(version TEXT, notes TEXT, features TEXT, fixes TEXT, changes TEXT)")
                val detail = "Shipped ".repeat(15)
                repeat(10) { idx ->
                    db.execSQL("INSERT INTO releases VALUES(?,?,?,?,?)", arrayOf("v1.$idx", detail, detail, detail, detail))
                }
            }
            runBlocking {
                sources.validateAndUpsert(local.copy(id = UUID.randomUUID().toString(), name = "Private notes",
                    accessPolicy = DataSourceAccessPolicy.ConversationOptIn))
            }
            if (android.os.Build.VERSION.SDK_INT >= 33) {
                instrumentation.uiAutomation.grantRuntimePermission(context.packageName, android.Manifest.permission.POST_NOTIFICATIONS)
            }
            fun waitForTag(tag: String) {
                composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }
            }
            fun field(tag: String): SemanticsNodeInteraction {
                composeRule.onNodeWithTag("scheduled.editor").performScrollToNode(hasTestTag(tag))
                return composeRule.onNodeWithTag(tag).performProductScrollTo()
            }

            fun chooseFormat(value: String) {
                field("scheduled.format").performProductClick()
                composeRule.onNodeWithTag("scheduled.format.$value").performProductClick()
            }

            composeRule.onNodeWithContentDescription(context.getString(R.string.scheduled_title)).performProductClick()
            waitForTag("scheduled.create")
            composeRule.onNodeWithTag("scheduled.create").performProductClick()
            waitForTag("scheduled.name")
            val name = "Review latest release"
            field("scheduled.name").performTextReplacement(name)
            field("scheduled-task-instruction").performTextReplacement("Summarize the latest changes.")
            chooseFormat("data_source")
            val empty = context.getString(R.string.scheduled_sources_empty)
            composeRule.waitUntil(10_000) { composeRule.onAllNodesWithText(empty).fetchSemanticsNodes().isNotEmpty() }
            field("scheduled.source.manage").assertIsDisplayed()
            captureScreenshot("android-source-empty.png")
            field("scheduled.source.manage").performProductClick()
            waitForTag("data.sources")
            composeRule.waitUntil(10_000) { composeRule.onAllNodesWithText("Private notes").fetchSemanticsNodes().isNotEmpty() }
            composeRule.onNodeWithText("Private notes").performProductScrollTo()
            composeRule.onNodeWithTag("data.sources.empty.add").assertDoesNotExist()
            captureScreenshot("android-source-manage.png")
            instrumentation.sendKeyDownUpSync(android.view.KeyEvent.KEYCODE_BACK)
            waitForTag("scheduled.source.retry")
            field("scheduled.name")
            composeRule.onNodeWithText(name).assertIsDisplayed()
            composeRule.onNodeWithText("Summarize the latest changes.").assertIsDisplayed()
            runBlocking {
                // A readable app-owned SQLite file needs no system grant. It is
                // eligible only after the user enables the source for new runs.
                val optIn = sources.validateAndUpsert(local.copy(accessPolicy = DataSourceAccessPolicy.ConversationOptIn))
                check(sources.automationChoices().none { it.id == optIn.id })
                val saved = sources.validateAndUpsert(local.copy(canonicalRevision = optIn.canonicalRevision))
                check(sources.automationChoices().any { it.id == saved.id && it.localOnly }) {
                    "Source not available after authorization: " + store.resolveDefaultDataSources()
                        .map { listOf(it.reason, it.policyReason, it.enabled, it.usable) }
                }
            }
            field("scheduled.source.retry").performProductClick()
            waitForTag("scheduled.source")
            field("scheduled.source").performProductClick()
            composeRule.onNodeWithText("Private notes").assertDoesNotExist()
            captureScreenshot("android-source-choices.png")
            composeRule.onNodeWithText(local.name).performProductClick()
            chooseFormat("url")
            field("scheduled.url").performTextReplacement("https://example.org/news")
            chooseFormat("agent")
            composeRule.onNodeWithTag("scheduled.url").assertDoesNotExist()
            chooseFormat("webhook")
            field("scheduled.webhook.help").assertIsDisplayed()
            captureScreenshot("android-webhook-guide.png")
            composeRule.onNodeWithTag("scheduled.url").assertDoesNotExist()
            field("schedule-save").assertIsNotEnabled()
            chooseFormat("data_source")
            waitForTag("scheduled.source")
            field("scheduled.source")
            composeRule.onNodeWithText(local.name).assertIsDisplayed()
            chooseFormat("url")
            field("scheduled.url")
            composeRule.onNodeWithText("https://example.org/news").assertIsDisplayed()
            chooseFormat("data_source")
            waitForTag("scheduled.source")
            field("scheduled.frequency").performProductClick()
            composeRule.onNodeWithTag("scheduled.frequency.manual").performProductScrollTo().performProductClick()
            field("scheduled.source")
            captureScreenshot("android-source-selected.png")
            field("schedule-save").performProductClick()
            composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag("scheduled.editor").fetchSemanticsNodes().isEmpty() }
            lateinit var viewModel: ScheduledActionsViewModel
            composeRule.activityRule.scenario.onActivity { activity ->
                viewModel = androidx.lifecycle.ViewModelProvider(activity)[ScheduledActionsViewModel::class.java]
            }
            composeRule.waitUntil(10_000) { viewModel.uiState.value.actions.any { it.name == name } }
            val action = viewModel.uiState.value.actions.single { it.name == name }
            assertEquals("manual", action.scheduleFrequency)
            assertEquals(local.id, action.url)
            val definition = checkNotNull(runtime.loadAutomationDefinition(action.id))
            assertEquals(listOf("personal_data" to "data_source:" + local.id), definition.spec.contextRefs)
            waitForTag("scheduled.edit." + action.id)
            composeRule.onNodeWithTag("scheduled.edit." + action.id).performProductScrollTo().performProductClick()
            waitForTag("scheduled.source")
            field("scheduled.source")
            composeRule.onNodeWithText(local.name).assertIsDisplayed()
            composeRule.onNodeWithText(local.id).assertDoesNotExist()

            val resolver = ScheduledActionSources(app, runtime, reader)
            val tools = com.nola.core.AndroidConversationDataTools(
                app, runtime, com.nola.data.health.AndroidHealthDataSource(app), sources,
            )
            val session = "automation:nightly:conversation"
            runBlocking {
                // Saving a registered source must not fetch its contents into the task prompt.
                check(resolver.load(action, definition.spec, session, "local") == null)
                val denied = runCatching { tools.schemas(session, "configured:not-here", automation = definition.spec) }
                check(denied.exceptionOrNull()?.message == context.getString(R.string.scheduled_source_unavailable))
                val offered = tools.schemas(session, "local:phone", automation = definition.spec)
                assertEquals("data_source_query", offered.single().getValue("name").jsonPrimitive.content)
                assertEquals(JsonArray(listOf(JsonPrimitive(local.id))), offered.single().getValue("source_ids"))
                check(!offered.toString().contains("v1.0") && !offered.toString().contains(local.location))
                check(runtime.listDataSourceUsage().none { it.sourceTitle == local.name && it.consumer == "automation" })
                sources.setEnabled(local.id, false)
                check(sources.automationChoices().none { it.id == local.id })
                val revoked = runCatching { tools.schemas(session, "local:phone", automation = definition.spec) }
                check(revoked.exceptionOrNull()?.message == context.getString(R.string.scheduled_source_unavailable))
            }
            chooseFormat("agent")
            chooseFormat("data_source")
            val unavailable = context.getString(R.string.scheduled_source_reselect)
            composeRule.waitUntil(10_000) { composeRule.onAllNodesWithText(unavailable).fetchSemanticsNodes().isNotEmpty() }
            composeRule.onNodeWithText(unavailable).performProductScrollTo()
            captureScreenshot("android-source-revoked.png")
            field("schedule-save").assertIsNotEnabled()
        } finally {
            client.close()
        }
    }

    private fun seedChatHistory(table: Boolean) {
        requireIsolatedProductTestUser(context)
        val id = historyId
        val now = System.currentTimeMillis()
        val file = AndroidApplicationRuntime.defaultDatabaseFile(context)
        AndroidApplicationRuntime(context, file).use { runtime ->
            runtime.createConversation(id, if (table) "城市漫步" else "长会话测试 · 5000 条消息", now, now, null)
        }
        SQLiteDatabase.openDatabase(
            file.path, null, SQLiteDatabase.OPEN_READWRITE or SQLiteDatabase.ENABLE_WRITE_AHEAD_LOGGING,
            { error("Corrupt long-history test fixture, preserving the database") },
        ).use { db ->
            db.beginTransaction()
            try {
                if (table) {
                    val answer = """
                        ## 城市漫步

                        推荐 Riverside 的 `路线A1`。

                        | 地点 | 公里 | 分钟 |
                        | :--- | :---: | ---: |
                        | 河滨公园 | 2.5 | 30 |
                        | 博物馆 | 1.8 | 8 |
                        | 中心广场 | 3.2 | 105 |
                    """.trimIndent()
                    db.execSQL("""
                        INSERT INTO events(scope,seq,kind,payload_json,created_at_ms) VALUES
                            (?,1,'user_message',json_object('id','walk','content','周末想徒步，帮我比较一下路线。'),?),
                            (?,2,'assistant_message',json_object('id','route','content',?),?)
                    """.trimIndent(), arrayOf(id, now, id, answer, now + 1))
                } else {
                    db.execSQL("""
                        WITH RECURSIVE positions(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM positions WHERE n<5000)
                        INSERT INTO events(scope,seq,kind,payload_json,created_at_ms)
                        SELECT ?,n,CASE WHEN n%2=1 THEN 'user_message' ELSE 'assistant_message' END,
                            CASE WHEN n%2=1 THEN json_object('id','user-'||n,'content',hex(zeroblob(2048)),
                                'display_text','请总结文档第 '||n||' 节。')
                            ELSE json_object('id','reply-'||n,'content','第 '||n||' 条回复'||char(10)||
                                '**项目进度**'||char(10)||'- 已完成资料整理','reasoning','整理文档中的关键信息。') END,?+n
                        FROM positions
                    """.trimIndent(), arrayOf(id, now))
                }
                db.execSQL("INSERT OR REPLACE INTO event_watermarks VALUES (?,1,?)", arrayOf(id, if (table) 2 else 5000))
                db.setTransactionSuccessful()
            } finally {
                db.endTransaction()
            }
        }
    }

    @Test
    fun tableFormattingInSavedConversation() {
        waitForWorkspaceReady()
        selectTab(R.string.tab_chat)
        fun open(tag: String) {
            composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }
            composeRule.onNodeWithTag(tag).performProductClick()
        }
        open("chat.conversation.$historyId")
        composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag("chat.table.expand").fetchSemanticsNodes().isNotEmpty() }
        composeRule.onNodeWithText("105").assertIsDisplayed()
        captureScreenshot("android-table-inline.png")
        open("chat.table.expand")
        composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag("chat.table.close").fetchSemanticsNodes().isNotEmpty() }
        captureScreenshot("android-table-expanded.png")
        open("chat.table.close")
        composeRule.waitUntil(10_000) { composeRule.onAllNodesWithTag("chat.table.copy").fetchSemanticsNodes().size == 1 }
        open("chat.table.copy")
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as android.content.ClipboardManager
        val copied = composeRule.runOnUiThread { clipboard.primaryClip?.getItemAt(0)?.text?.toString() }
        assertEquals("| :--- | :---: | ---: |", copied?.lines()?.getOrNull(1))
        assertEquals("| 中心广场 | 3.2 | 105 |", copied?.lines()?.last())
    }

    @Test
    fun testLongHistoryPaging() {
        waitForWorkspaceReady()
        selectTab(R.string.tab_chat)
        val id = historyId
        fun open(tag: String) {
            composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }
            composeRule.onNodeWithTag(tag).performProductClick()
        }
        // The initial directory and its chosen row come from the same
        // snapshot, even when hydrating a long transcript takes longer.
        val row = "chat.conversation.$id"
        composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag(row).fetchSemanticsNodes().isNotEmpty() }
        val initialRow = composeRule.onNodeWithTag(row).assertIsSelected().fetchSemanticsNode().boundsInWindow
        composeRule.onAllNodesWithText(context.getString(R.string.chat_loading_conversation)).assertCountEquals(0)
        val withPreview = hasTestTag(row) and hasText("第 5000 条回复", substring = true)
        composeRule.waitUntil(15_000) { composeRule.onAllNodes(withPreview).fetchSemanticsNodes().isNotEmpty() }
        val populatedRow = composeRule.onNode(withPreview).assertIsSelected().fetchSemanticsNode().boundsInWindow
        assertEquals(initialRow.top, populatedRow.top, 1f)
        assertEquals(initialRow.height, populatedRow.height, 1f)
        captureScreenshot("history-directory.png")
        open("chat.conversations.new")
        open("chat.conversation.back")
        composeRule.waitUntil(15_000) { composeRule.onAllNodesWithTag(row).fetchSemanticsNodes().isNotEmpty() }
        val started = android.os.SystemClock.elapsedRealtime()
        composeRule.onNodeWithTag(row).performProductClick()
        val list = composeRule.onNodeWithTag("chat-transcript-list")
        fun ids() = composeRule.onAllNodesWithTag("chat-transcript-list").fetchSemanticsNodes()
            .firstOrNull()?.config?.get(ChatTranscriptMessageIds).orEmpty()
        composeRule.waitUntil(15_000) { ids().size == 80 }
        assertEquals("user-4921", ids().first())
        assertEquals("reply-5000", ids().last())
        composeRule.onNodeWithText("请总结文档第 4999 节。", substring = true).assertIsDisplayed()
        composeRule.onNodeWithText("第 5000 条回复", substring = true).assertIsDisplayed()
        android.util.Log.i("HistoryOpening", "5000 rows, tap through Compose detection: ${android.os.SystemClock.elapsedRealtime() - started}ms")
        captureScreenshot("history-open.png")
        // A real drag hands control to the reader before the indexed scroll.
        list.performTouchInput { swipeDown() }
        composeRule.waitForIdle()
        captureScreenshot("history-before.png")
        list.performScrollToIndex(0)
        // The first visible header automatically loads exactly one page.
        composeRule.waitUntil(15_000) { ids().size == 160 }
        assertEquals((4841..5000).map { if (it % 2 == 1) "user-$it" else "reply-$it" }, ids())
        fun anchorTop(section: Int): Float = composeRule
            .onNodeWithText("请总结文档第 $section 节。", substring = true)
            .assertIsDisplayed().fetchSemanticsNode().boundsInRoot.top
        val top = anchorTop(4921)
        captureScreenshot("history-anchor.png")
        list.performScrollToIndex(0)
        composeRule.waitUntil(15_000) { ids().size == 240 }
        assertEquals((4761..5000).map { if (it % 2 == 1) "user-$it" else "reply-$it" }, ids())
        assertEquals(top, anchorTop(4841), 1f)
        captureScreenshot("history-after.png")
    }

    @Test
    fun testCoreStoreAndUnsupportedDbRejection() {
        assertTrue("Native Rust JNI application library must be loaded", AgentCoreNative.isApplicationAvailable)
        val sandbox = File(context.cacheDir, "nola-store-contract-${System.nanoTime()}").apply { mkdirs() }
        try {
            // 1. Legacy SQLite v1 database (user_version = 1) must be cleanly rejected and left untouched.
            val v1Db = File(sandbox, "legacy-v1.db")
            SQLiteDatabase.openOrCreateDatabase(v1Db, null).use { db ->
                db.execSQL("PRAGMA user_version = 1;")
                db.execSQL("CREATE TABLE legacy_marker (id INTEGER PRIMARY KEY, note TEXT NOT NULL);")
                db.execSQL("INSERT INTO legacy_marker (id, note) VALUES (1, 'do-not-mutate');")
            }
            val v1BytesBefore = v1Db.readBytes()
            assertEquals(0L, AgentCoreNative.nativeApplicationOpen(v1Db.absolutePath.encodeToByteArray()))
            assertTrue(
                "AndroidApplicationRuntime must reject legacy v1 SQLite databases",
                runCatching { AndroidApplicationRuntime(context, v1Db).close() }.isFailure,
            )
            assertTrue("Legacy v1 database file must not be deleted", v1Db.isFile)
            assertArrayEquals("Legacy v1 database bytes must remain untouched", v1BytesBefore, v1Db.readBytes())

            // 2. Corrupt non-SQLite database file must be rejected cleanly without deleting or rewriting it.
            val corruptDb = File(sandbox, "corrupt.db")
            val corruptBytes = "not-a-valid-sqlite-database-header".toByteArray(Charsets.UTF_8)
            corruptDb.writeBytes(corruptBytes)
            assertEquals(0L, AgentCoreNative.nativeApplicationOpen(corruptDb.absolutePath.encodeToByteArray()))
            assertTrue(
                "AndroidApplicationRuntime must reject corrupt database files",
                runCatching { AndroidApplicationRuntime(context, corruptDb).close() }.isFailure,
            )
            assertArrayEquals("Corrupt database bytes must remain untouched", corruptBytes, corruptDb.readBytes())

            // 3. Clean v2 database persists conversations, model profiles, and memories across cold reopen.
            val v2Db = File(sandbox, "v2-product.db")
            val now = System.currentTimeMillis()
            val convId = "conv-${UUID.randomUUID()}"
            val modelId = "model-${UUID.randomUUID()}"
            val memoryId = "mem-${UUID.randomUUID()}"

            AndroidApplicationRuntime(context, v2Db).use { runtime ->
                runtime.createConversation(convId, "Android v2 Roundtrip", now, now, null)
                val row = runtime.listRootConversationHeaders().single { it.id == convId }
                assertTrue(!row.shelf.pinned)
                runtime.patchConversationConfiguration(convId, requireNotNull(row.configurationRevision),
                    """{"isPinned":true}""").requireCommitted()
                runtime.upsertModelProfile(
                    CanonicalModelProfile(
                        id = modelId,
                        displayName = "LAN Roundtrip Model",
                        provider = "openai-compatible",
                        modelName = "lan-roundtrip-model",
                        runtime = "remote",
                        sourceJson = """{"baseURL":"http://127.0.0.1:8080/v1","wireProtocol":"chat_completions","credentialRequired":false,"capabilities":["chat"]}""",
                        parametersJson = "{}",
                        selected = true,
                        enabled = true,
                        revision = 0,
                        createdAtMs = now,
                        updatedAtMs = now,
                    ),
                )
                runtime.upsertMemory(
                    StructuredMemoryRecord(
                        id = memoryId,
                        owner = buildJsonObject { put("kind", "user") },
                        namespace = "personal",
                        scope = "global",
                        kind = "preference",
                        content = "Prefer concise Chinese summaries",
                        confidence = 0.9,
                        provenanceKind = "explicit_user",
                        sourceReference = "android-e2e-test",
                        observedAt = now,
                        createdAt = now,
                        updatedAt = now,
                    ),
                )
            }

            AndroidApplicationRuntime(context, v2Db).use { reopened ->
                val conversation = reopened.loadConversation(convId)
                assertNotNull("Conversation must survive cold SQLite reopen", conversation)
                assertEquals("Android v2 Roundtrip", conversation?.title)
                val pinned = reopened.listRootConversationHeaders().single { it.id == convId }
                assertTrue("Pinned state must survive cold SQLite reopen", pinned.shelf.pinned)
                assertEquals("Pinning must not change last activity", now, pinned.updatedAtMs)
                reopened.patchConversationConfiguration(convId, requireNotNull(pinned.configurationRevision),
                    """{"isPinned":false}""").requireCommitted()
                assertTrue(!reopened.listRootConversationHeaders().single { it.id == convId }.shelf.pinned)

                val profile = reopened.listModelProfiles().singleOrNull { it.id == modelId }
                assertNotNull("Model profile must survive cold SQLite reopen", profile)
                assertEquals("lan-roundtrip-model", profile?.modelName)
                assertTrue("Model profile enabled flag must persist", profile?.enabled == true)

                val memory = reopened.listMemories().singleOrNull { it.id == memoryId }
                assertNotNull("Structured memory must survive cold SQLite reopen", memory)
                assertEquals("Prefer concise Chinese summaries", memory?.content)
            }
        } finally {
            sandbox.deleteRecursively()
        }
    }

    // -------------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------------

    private fun loadRealModelFixture(): RealModelFixture? {
        val args = InstrumentationRegistry.getArguments()
        val argEndpoint = args.getString("realLlmEndpoint")?.trim().orEmpty()
        val argModel = args.getString("realLlmModel")?.trim().orEmpty()
        val argKey = args.getString("realLlmApiKey")?.trim().orEmpty()
        val argProtocol = args.getString("realLlmProtocol")?.trim().orEmpty()
        if (argEndpoint.isNotEmpty() && argModel.isNotEmpty()) {
            return RealModelFixture(
                endpoint = argEndpoint,
                model = argModel,
                apiKey = argKey,
                protocol = argProtocol.ifEmpty { "chat_completions" },
            )
        }
        val candidateFiles = listOf(
            File("/data/local/tmp/nola-real-llm-e2e.json"),
            File(context.filesDir, "nola-real-llm-e2e.json"),
        )
        val file = candidateFiles.firstOrNull { it.isFile && it.canRead() } ?: return null
        val jsonObj = runCatching { JSONObject(file.readText()) }.getOrNull() ?: return null
        val endpoint = (jsonObj.optString("endpoint").ifBlank { jsonObj.optString("baseUrl") })
            .ifBlank { jsonObj.optString("base_url") }.trim()
        val model = jsonObj.optString("model").trim()
        val apiKey = jsonObj.optString("apiKey").ifBlank { jsonObj.optString("api_key") }.trim()
        val protocol = jsonObj.optString("protocol").ifBlank { jsonObj.optString("wireProtocol") }
            .trim().ifEmpty { "chat_completions" }
        if (endpoint.isEmpty() || model.isEmpty()) return null
        return RealModelFixture(endpoint = endpoint, model = model, apiKey = apiKey, protocol = protocol)
    }

    private suspend fun configureRealLanModel(
        runtime: AndroidApplicationRuntime,
        tokens: SecureTokenStore,
        memoryProfile: MemoryProfileDataStore,
        preferences: PreferenceDataStore,
        fixture: RealModelFixture,
    ) {
        val alreadyConfigured = runtime.listModelProfiles().any { profile ->
            profile.provider == "openai-compatible" &&
                profile.runtime == "remote" &&
                profile.deletedAtMs == null &&
                profile.enabled &&
                profile.modelName == fixture.model &&
                runCatching {
                    val src = Json.parseToJsonElement(profile.sourceJson).jsonObject
                    src["baseURL"]?.jsonPrimitive?.content == fixture.endpoint &&
                        src["wireProtocol"]?.jsonPrimitive?.content == fixture.protocol
                }.getOrDefault(false)
        }
        if (alreadyConfigured) {
            if (fixture.apiKey.isNotEmpty()) {
                tokens.saveLocalModelApiKey(fixture.apiKey)
            }
        } else {
            memoryProfile.saveAgentLlmConfig(
                endpoint = fixture.endpoint,
                apiKey = fixture.apiKey,
                model = fixture.model,
                wireProtocol = fixture.protocol,
            )
        }
        memoryProfile.configuredApiModelProfiles()
            .map(CanonicalModelProfile::toConfiguredModelInfo)
            .firstOrNull { it.id == fixture.model || it.name == fixture.model }
            ?.let { configured ->
                if (InstrumentationRegistry.getArguments().getString("realLlmToolCalls") == "true" &&
                    !configured.executionCapabilities.toolCalls) {
                    memoryProfile.updateModelExecutionCapabilities(requireNotNull(configured.profileId),
                        requireNotNull(configured.profileRevision), configured.executionCapabilities.copy(toolCalls = true))
                }
                com.nola.data.local.AppDefaultModel(preferences, runtime).choose(configured)
            }
    }

    private fun openConversationAccessMenu() {
        composeRule.onNodeWithTag("chat.topbar.more").assertIsDisplayed().performProductClick()
        val entry = hasTestTag("chat.topbar.access") and isEnabled()
        composeRule.waitUntil(10_000) { composeRule.onAllNodes(entry).fetchSemanticsNodes().size == 1 }
        composeRule.onNode(entry).performProductClick()
    }

    private fun waitForWorkspaceReady() {
        val skip = hasText(context.getString(R.string.onboarding_guide_action_later))
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodes(primaryNavigation or skip).fetchSemanticsNodes().isNotEmpty()
        }
        if (composeRule.onAllNodes(primaryNavigation).fetchSemanticsNodes().isEmpty()) {
            composeRule.onNode(skip).performProductClick()
        }
        composeRule.waitUntil(20_000) {
            composeRule.onAllNodes(primaryNavigation).fetchSemanticsNodes().isNotEmpty()
        }
    }

    private fun selectTab(labelRes: Int) {
        val label = context.getString(labelRes)
        val destination = (hasText(label) or hasContentDescription(label)) and hasAnyAncestor(primaryNavigation)
        composeRule.waitUntil(15_000) {
            composeRule.onAllNodes(destination).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNode(destination).performProductClick()
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodes(destination and isSelected()).fetchSemanticsNodes().isNotEmpty()
        }
    }

    private fun confirmFixtureCapabilitiesIfPresent(modelId: String) {
        val rowMatcher = hasAnyAncestor(hasTestTag(MODEL_ROW_TEST_TAG_PREFIX + modelId))
        val capDesc = context.getString(R.string.models_execution_capabilities)
        val directCapMatcher = hasContentDescription(capDesc) and rowMatcher
        val moreMatcher = hasContentDescription(context.getString(R.string.intelligence_more)) and rowMatcher
        if (composeRule.onAllNodes(directCapMatcher, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()) {
            composeRule.onNode(directCapMatcher, useUnmergedTree = true).performProductScrollTo().performProductClick()
        } else if (composeRule.onAllNodes(moreMatcher, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()) {
            composeRule.onNode(moreMatcher, useUnmergedTree = true).performProductScrollTo().performProductClick()
            if (composeRule.onAllNodesWithText(capDesc).fetchSemanticsNodes().isEmpty()) return
            composeRule.onNodeWithText(capDesc).performProductClick()
        } else {
            return
        }
        val hint = context.getString(R.string.models_execution_capabilities_hint)
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodesWithText(hint).fetchSemanticsNodes().isNotEmpty()
        }
        if (InstrumentationRegistry.getArguments().getString("realLlmToolCalls") == "true") {
            val toggle = composeRule.onNodeWithText(context.getString(R.string.models_execution_tools))
            if (toggle.fetchSemanticsNode().config.getOrNull(SemanticsProperties.ToggleableState) ==
                androidx.compose.ui.state.ToggleableState.Off) {
                toggle.performProductScrollTo().performProductClick()
            }
            assertEquals(androidx.compose.ui.state.ToggleableState.On,
                toggle.fetchSemanticsNode().config.getOrNull(SemanticsProperties.ToggleableState))
        }
        val save = composeRule.onNodeWithText(context.getString(R.string.common_save))
        if (save.fetchSemanticsNode().config.contains(SemanticsProperties.Disabled)) {
            composeRule.onNodeWithText(context.getString(R.string.common_cancel)).performProductScrollTo().performProductClick()
        } else {
            save.performProductScrollTo().performProductClick()
        }
        composeRule.waitUntil(10_000) {
            composeRule.onAllNodesWithText(hint).fetchSemanticsNodes().isEmpty()
        }
    }

    private fun captureScreenshot(fileName: String) {
        composeRule.waitForIdle()
        SystemClock.sleep(350)
        val dir = File(context.filesDir, "e2e-screenshots").apply { mkdirs() }
        val target = File(dir, fileName)
        val bitmap = checkNotNull(composeRule.runOnUiThread { instrumentation.uiAutomation.takeScreenshot() }) {
            "uiAutomation.takeScreenshot() returned null for $fileName"
        }
        try {
            target.outputStream().use { out ->
                check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)) {
                    "Failed to write screenshot PNG for $fileName"
                }
            }
        } finally {
            bitmap.recycle()
        }
    }

    private fun SemanticsNodeInteraction.performProductScrollTo(): SemanticsNodeInteraction {
        val previous = composeRule.mainClock.autoAdvance
        composeRule.mainClock.autoAdvance = true
        try {
            performScrollTo()
            composeRule.mainClock.advanceTimeBy(300)
            composeRule.waitForIdle()
        } finally {
            composeRule.mainClock.autoAdvance = previous
        }
        return this
    }

    private fun assertChatMessageAndComposerGeometry() {
        val rootBounds = composeRule.onRoot().getUnclippedBoundsInRoot()
        assertTrue("Root width must be positive, got ${rootBounds.width}", rootBounds.width > 200.dp)

        val messageNodes = composeRule.onAllNodesWithTag(CHAT_STREAMING_MARKDOWN_TEST_TAG, useUnmergedTree = true)
        val count = messageNodes.fetchSemanticsNodes().size
        assertTrue("Expected at least one rendered markdown message node", count > 0)
        val lastMessageBounds = messageNodes[count - 1].getUnclippedBoundsInRoot()
        assertTrue(
            "Rendered message must have non-zero bounds, got ${lastMessageBounds.width}x${lastMessageBounds.height}",
            lastMessageBounds.width > 0.dp && lastMessageBounds.height > 0.dp,
        )
        assertTrue(
            "Rendered message must not clip horizontally (${lastMessageBounds.left}..${lastMessageBounds.right} vs ${rootBounds.left}..${rootBounds.right})",
            lastMessageBounds.left >= rootBounds.left - 1.dp && lastMessageBounds.right <= rootBounds.right + 1.dp,
        )

        val composerBounds = composeRule.onNodeWithTag("chat.composer", useUnmergedTree = true).getUnclippedBoundsInRoot()
        assertTrue(
            "Composer must have non-zero bounds and zero horizontal clipping (${composerBounds.width}x${composerBounds.height}, right=${composerBounds.right} vs ${rootBounds.right})",
            composerBounds.width > 100.dp && composerBounds.height > 32.dp && composerBounds.right <= rootBounds.right + 1.dp,
        )
    }

    private fun awaitRealReply(
        expectedMarker: String, expectUninterruptedHost: Boolean = false, expectReasoning: Boolean = false,
        keepReasoningOpen: Boolean = false, expectedPreamble: String? = null,
    ) {
        // Drive Compose frames explicitly during streaming so active progress animations cannot deadlock waitForIdle.
        var renderedReply = ""
        var composerIdle = false
        var sawLiveReasoning = false
        val activity = hasTestTag("chat.reply.activity") or hasTestTag("chat.tool.activity")
        fun visibleReasoning() = composeRule.onAllNodesWithTag("assistant.reasoning.block", useUnmergedTree = true)
            .fetchSemanticsNodes().any {
                it.boundsInRoot.height > 0f && (it.config.getOrNull(ThinkingBodyVisibleCharactersKey) ?: 0) > 0
            }
        val matches: (String) -> Boolean = if (expectedMarker.all(Char::isDigit)) {
            { text -> text.trim() == expectedMarker }
        } else {
            { text -> expectedMarker in text }
        }
        val previousAutoAdvance = composeRule.mainClock.autoAdvance
        composeRule.mainClock.autoAdvance = false
        try {
            val deadline = SystemClock.elapsedRealtime() + 90_000L
            while (SystemClock.elapsedRealtime() < deadline) {
                composeRule.mainClock.advanceTimeBy(64)
                if (expectUninterruptedHost) {
                    val recovery = context.getString(R.string.chat_awaiting_recovery)
                    composeRule.onNodeWithText(recovery).assertDoesNotExist()
                }
                val streamingNodes = composeRule
                    .onAllNodesWithTag(CHAT_STREAMING_MARKDOWN_TEST_TAG, useUnmergedTree = true)
                    .fetchSemanticsNodes()
                val sources = streamingNodes.mapNotNull {
                    it.config.getOrNull(ChatStreamingMarkdownSourceKey)
                        ?: it.config.getOrNull(StreamingMarkdownPresentedTextKey)
                }
                renderedReply = sources.firstOrNull(matches) ?: sources.lastOrNull().orEmpty()
                composerIdle = composeRule
                    .onAllNodesWithTag("chat.composer", useUnmergedTree = true)
                    .fetchSemanticsNodes()
                    .any { it.boundsInRoot.width > 0f && it.config.getOrNull(ChatComposerGenerationActiveKey) == false }
                if (expectReasoning && !composerIdle && !sawLiveReasoning && visibleReasoning()) {
                    assertEquals(1, composeRule.onAllNodes(activity).fetchSemanticsNodes().size)
                    sawLiveReasoning = true
                    if (!keepReasoningOpen) captureScreenshot("android-reasoning-streaming.png")
                    if (keepReasoningOpen) {
                        composeRule.onNode(activity).performClick()
                        composeRule.mainClock.advanceTimeBy(350)
                        assertTrue("The live reasoning did not collapse", !visibleReasoning())
                        composeRule.onNode(activity).performClick()
                        composeRule.mainClock.advanceTimeBy(350)
                        assertTrue(visibleReasoning())
                        assertTrue("The manual disclosure needs a longer live turn",
                            composeRule.onAllNodesWithTag("chat.composer", useUnmergedTree = true)
                                .fetchSemanticsNodes().any { it.config.getOrNull(ChatComposerGenerationActiveKey) == true })
                    }
                }
                if (matches(renderedReply) && composerIdle) break
                SystemClock.sleep(100)
            }
            composeRule.mainClock.advanceTimeBy(256)
        } finally {
            composeRule.mainClock.autoAdvance = previousAutoAdvance
        }
        assertTrue(
            "Expected real LAN model reply containing $expectedMarker (idle=$composerIdle), got: $renderedReply",
            matches(renderedReply) && composerIdle,
        )
        if (expectUninterruptedHost) {
            val stop = hasContentDescription(context.getString(R.string.chat_stop))
            val send = hasContentDescription(context.getString(R.string.chat_send))
            // Wait for the icon cross-fade as well as the composer's logical state.
            composeRule.waitUntil(5_000) {
                composeRule.onAllNodes(stop).fetchSemanticsNodes().isEmpty() &&
                    composeRule.onAllNodes(send).fetchSemanticsNodes().any { it.boundsInRoot.width > 0f }
            }
        }
        if (expectReasoning || expectedPreamble != null) {
            if (expectReasoning) assertTrue("The real model did not display live reasoning", sawLiveReasoning)
            val note = expectedPreamble?.let { text ->
                assertTrue("Tool preamble leaked into the final Markdown", text !in renderedReply)
                hasText(text, substring = true) and hasAnyAncestor(hasTestTag("chat.reply.preamble"))
            }
            fun hasNote() = note != null && composeRule.onAllNodes(note, useUnmergedTree = true)
                .fetchSemanticsNodes().isNotEmpty()
            if (keepReasoningOpen) {
                assertTrue("The explicit expansion was lost on commit", visibleReasoning())
            } else {
                composeRule.waitUntil(5_000) { !visibleReasoning() && !hasNote() }
                composeRule.onNode(activity).performProductClick()
            }
            composeRule.waitUntil(5_000) { (!expectReasoning || visibleReasoning()) && (note == null || hasNote()) }
            captureScreenshot("android-reasoning-history.png")
            composeRule.onNode(activity).performProductClick()
            composeRule.waitUntil(5_000) { !visibleReasoning() && !hasNote() }
        }
    }

    private fun SemanticsNodeInteraction.performProductInput(text: String): SemanticsNodeInteraction {
        val previous = composeRule.mainClock.autoAdvance
        composeRule.mainClock.autoAdvance = true
        try {
            performTextInput(text)
            composeRule.mainClock.advanceTimeBy(64)
            composeRule.waitForIdle()
        } finally {
            composeRule.mainClock.autoAdvance = previous
        }
        return this
    }

    private fun SemanticsNodeInteraction.performProductClick(): SemanticsNodeInteraction {
        val previous = composeRule.mainClock.autoAdvance
        composeRule.mainClock.autoAdvance = true
        try {
            performClick()
            composeRule.mainClock.advanceTimeBy(350)
            composeRule.waitForIdle()
        } finally {
            composeRule.mainClock.autoAdvance = previous
        }
        return this
    }
}

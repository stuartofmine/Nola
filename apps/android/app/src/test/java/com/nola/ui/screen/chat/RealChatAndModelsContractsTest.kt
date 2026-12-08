package com.nola.ui.screen.chat

import androidx.compose.ui.graphics.Color
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.ApplicationCommandEffect
import com.nola.domain.model.ModelInfo
import com.nola.domain.projection.CitationRange
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.projection.SourceLocation
import com.nola.ui.components.NolaColors
import com.nola.ui.theme.DarkColors
import com.nola.ui.theme.LightColors
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RealChatAndModelsContractsTest {
    private fun cmd(type: String): JsonObject = buildJsonObject { put("type", type) }

    private fun resolveAndroidResDir(): File =
        listOf(File("src/main/res"), File("apps/android/app/src/main/res"))
            .firstOrNull(File::isDirectory)
            ?: error("Could not locate Android res directory from ${File(".").absolutePath}")

    private fun parseStringsXml(file: File): Map<String, String> {
        val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file)
        val nodes = doc.getElementsByTagName("string")
        val result = linkedMapOf<String, String>()
        for (i in 0 until nodes.length) {
            val node = nodes.item(i)
            val name = node.attributes?.getNamedItem("name")?.nodeValue?.takeIf(String::isNotBlank) ?: continue
            result[name] = node.textContent.orEmpty().trim()
        }
        return result
    }

    @Test
    fun readOnlyCommandAllowlistIncludesChatGptPlanAndExecutionBackends() {
        assertTrue(ApplicationCommandEffect.isObservation(cmd("chatgpt_plan_status")))
        assertTrue(ApplicationCommandEffect.isObservation(cmd("execution_backends_list")))
        assertTrue(ApplicationCommandEffect.isObservation(cmd("execution_backends_usage")))
        assertTrue(ApplicationCommandEffect.isObservation(cmd("conversation_runtime_snapshot")))
        assertTrue(ApplicationCommandEffect.isObservation(cmd("conversation_control_get")))
    }

    @Test
    fun activityBlockStaysLiveAfterToolCompletionUntilTextFollows() {
        val reasoning = ConversationProjectionV1.Part.Reasoning(
            partId = "p1",
            revision = 1L,
            state = ConversationProjectionV1.ActivityState.Completed,
            summary = "checking search results",
            title = "Thinking",
        )
        val completedTool = ConversationProjectionV1.Part.Tool(
            partId = "p2",
            revision = 2L,
            toolCallId = "tc1",
            capabilityId = "web_search",
            executionSource = com.nola.domain.projection.ToolExecutionSource.Model,
            state = ConversationProjectionV1.ActivityState.Completed,
            displayKey = null,
            input = buildJsonObject {},
            output = null,
            affectedResources = emptyList(),
            title = "Web Search",
        )
        val bodyText = ConversationProjectionV1.Part.Text(
            partId = "p3",
            revision = 3L,
            markdown = "Here is the answer.",
            isFinal = false,
        )

        val blocksBeforeText = canonicalMessageBlocks(listOf(reasoning, completedTool))
        assertEquals(1, blocksBeforeText.size)
        val activityBlock = blocksBeforeText[0] as CanonicalMessageBlock.Activity
        assertTrue(
            "Activity block with completed tool must stay live while streaming with no trailing text",
            isActivityBlockLive(activityBlock, blocksBeforeText, isStreaming = true),
        )

        val blocksWithText = canonicalMessageBlocks(listOf(reasoning, completedTool, bodyText))
        assertEquals(2, blocksWithText.size)
        assertFalse(
            "Activity block must stop spinning once public text follows it",
            isActivityBlockLive(blocksWithText[0] as CanonicalMessageBlock.Activity, blocksWithText, isStreaming = true),
        )
    }

    @Test
    fun executionProcessHeadingStaysThinkingWhileLiveAndNeverShowsExecutionProcess() {
        assertEquals(
            "思考中",
            executionProcessHeading(live = true, currentTitle = null, processing = "思考中", history = "思考过程"),
        )
        assertEquals(
            "网页搜索",
            executionProcessHeading(live = true, currentTitle = "网页搜索", processing = "思考中", history = "思考过程"),
        )
        assertEquals(
            "思考过程",
            executionProcessHeading(live = false, currentTitle = null, processing = "思考中", history = "思考过程"),
        )
    }

    @Test
    fun allNineLocaleStringsXmlIncludeChatGptPlanKeysAndRealChineseCopy() {
        val resDir = resolveAndroidResDir()
        val nineLocaleDirs = listOf(
            "values",
            "values-zh",
            "values-zh-rTW",
            "values-ja",
            "values-ko",
            "values-de",
            "values-es",
            "values-fr",
            "values-ru",
        )
        val chatGptKeys = listOf(
            "models_chatgpt_title",
            "models_chatgpt_subtitle",
            "models_chatgpt_sign_in_button",
            "models_chatgpt_pending",
            "models_chatgpt_reopen",
            "models_chatgpt_refresh",
            "models_chatgpt_sign_out",
            "models_chatgpt_use",
        )
        val thinkingKeys = listOf("chat_thinking", "thinking_process")

        val parsedByLocale = linkedMapOf<String, Map<String, String>>()
        for (localeDir in nineLocaleDirs) {
            val stringsFile = File(resDir, "$localeDir/strings.xml")
            assertTrue("Missing $localeDir/strings.xml at ${stringsFile.absolutePath}", stringsFile.isFile)
            val strings = parseStringsXml(stringsFile)
            parsedByLocale[localeDir] = strings
            for (key in chatGptKeys + thinkingKeys) {
                val value = strings[key]
                assertTrue(
                    "Missing or blank <string name=\"$key\"> in $localeDir/strings.xml",
                    !value.isNullOrBlank(),
                )
            }
        }

        val hanRegex = Regex("\\p{IsHan}")
        val zhStrings = parsedByLocale.getValue("values-zh")
        for (key in listOf("models_chatgpt_title", "chat_thinking", "thinking_process")) {
            val zhValue = zhStrings.getValue(key)
            assertTrue(
                "Expected real Chinese (Han) characters for $key in values-zh/strings.xml, got: '$zhValue'",
                hanRegex.containsMatchIn(zhValue),
            )
        }
    }

    @Test
    fun canonicalBibliographyDeduplicatesDuplicateUrlsWhilePreservingDistinctPagesRangesAndTitles() {
        val textPart = ConversationProjectionV1.Part.Text(
            partId = "t1",
            revision = 1L,
            markdown = "Referenced facts.",
            isFinal = true,
        )
        val sourceA1 = ConversationProjectionV1.Part.Source(
            partId = "s1",
            revision = 2L,
            sourceId = "src-1",
            title = "Nola Architecture Guide",
            uri = "https://example.com/nola-guide",
            mimeType = "text/html",
            snippet = "Authoritative Rust core",
        )
        val sourceADuplicate = ConversationProjectionV1.Part.Source(
            partId = "s2",
            revision = 3L,
            sourceId = "src-1-dup",
            title = "Duplicate Alias Title",
            uri = "https://example.com/nola-guide",
            mimeType = "text/html",
            snippet = "Duplicate entry",
        )
        val citationPage1 = ConversationProjectionV1.Part.Citation(
            partId = "c1",
            revision = 4L,
            sourceId = "src-pdf",
            title = "Runtime Spec PDF",
            uri = "https://example.com/spec.pdf",
            originToolCallId = "tc-read",
            page = 1UL,
            lineStart = null,
            lineEnd = null,
            rangeStart = 10UL,
            rangeEnd = 25UL,
            citationId = "cit-1",
            mimeType = "application/pdf",
            location = SourceLocation(page = 1UL, lineStart = null, lineEnd = null, section = "Overview"),
        )
        val citationPage1Duplicate = citationPage1.copy(
            partId = "c2",
            revision = 5L,
            citationId = "cit-1-dup",
        )
        val citationPage2SameUrl = citationPage1.copy(
            partId = "c3",
            revision = 6L,
            page = 2UL,
            citationId = "cit-2",
            location = SourceLocation(page = 2UL, lineStart = null, lineEnd = null, section = "Snapshots"),
        )
        val citationPage1DifferentRange = citationPage1.copy(
            partId = "c4",
            revision = 7L,
            rangeStart = 40UL,
            rangeEnd = 60UL,
            citationId = "cit-3",
        )

        val bibliography = canonicalBibliography(
            listOf(
                textPart,
                sourceA1,
                sourceADuplicate,
                citationPage1,
                citationPage1Duplicate,
                citationPage2SameUrl,
                citationPage1DifferentRange,
            ),
        )

        assertEquals(4, bibliography.size)
        assertEquals("s1", bibliography[0].first.partId)
        assertEquals("Nola Architecture Guide", bibliography[0].second.title)
        assertEquals("https://example.com/nola-guide", bibliography[0].second.uri)

        assertEquals("c1", bibliography[1].first.partId)
        assertEquals("Runtime Spec PDF", bibliography[1].second.title)
        assertEquals(SourceLocation(page = 1UL, lineStart = null, lineEnd = null, section = "Overview"), bibliography[1].second.location)
        assertEquals(CitationRange(10UL, 25UL), bibliography[1].second.range)

        assertEquals("c3", bibliography[2].first.partId)
        assertEquals(SourceLocation(page = 2UL, lineStart = null, lineEnd = null, section = "Snapshots"), bibliography[2].second.location)

        assertEquals("c4", bibliography[3].first.partId)
        assertEquals(CitationRange(40UL, 60UL), bibliography[3].second.range)
    }

    @Test
    fun chatGptPlanStatusAndModelInfoPreserveCanonicalProfileSelectionId() {
        val signedOut = AndroidApplicationRuntime.ChatGptPlanStatus(state = "signed_out")
        assertEquals("signed_out", signedOut.state)
        assertNull(signedOut.attemptId)
        assertNull(signedOut.authorizationUrl)
        assertNull(signedOut.account)
        assertNull(signedOut.error)
        assertTrue(signedOut.models.isEmpty())

        val planModel = AndroidApplicationRuntime.ChatGptPlanModel(
            id = "chatgpt-plan:abc/gpt-5.4",
            name = "GPT-5.4",
        )
        val signedIn = AndroidApplicationRuntime.ChatGptPlanStatus(
            state = "signed_in",
            account = "user@example.com",
            models = listOf(planModel),
        )
        assertEquals("signed_in", signedIn.state)
        assertEquals("user@example.com", signedIn.account)
        assertEquals(1, signedIn.models.size)
        assertEquals("chatgpt-plan:abc/gpt-5.4", signedIn.models.single().id)
        assertEquals("GPT-5.4", signedIn.models.single().name)

        val chatGptModelInfo = ModelInfo(
            id = "gpt-5.4",
            name = "GPT-5.4",
            source = ModelInfo.ModelSource.Cloud,
            profileId = "chatgpt-plan:abc/gpt-5.4",
        )
        assertEquals("gpt-5.4", chatGptModelInfo.id)
        assertEquals("chatgpt-plan:abc/gpt-5.4", chatGptModelInfo.selectionId)
        assertEquals("chatgpt-plan:abc/gpt-5.4", chatGptModelInfo.parameterProfileId)

        val directModelInfo = ModelInfo(
            id = "gpt-5.4",
            name = "GPT-5.4",
            source = ModelInfo.ModelSource.Cloud,
        )
        assertEquals("gpt-5.4", directModelInfo.selectionId)
    }

    @Test
    fun nolaColorsAndThemePreserveWarmPorcelainInvariants() {
        assertEquals(Color(0xFFF7F6F3), NolaColors.bgLight)
        assertEquals(Color(0xFF09090B), NolaColors.bgDark)
        assertEquals(Color(0xFFF7F6F3), LightColors.background)
        assertEquals(Color(0xFF09090B), DarkColors.background)
    }
}

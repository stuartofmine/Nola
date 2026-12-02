// SPDX-License-Identifier: Apache-2.0
package com.nola

import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.ui.components.isSafeHttpLinkDestination
import com.nola.ui.screen.chat.visibleMessageDisplayText
import com.nola.ui.screen.models.isDirectGgufUrlQuery
import com.nola.ui.screen.scheduled.scheduleFrequencyLabelRes
import com.nola.ui.screen.settings.parseSoftwareUpdateSnapshot
import java.io.File
import java.io.IOException
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class AndroidTwentyFourBugFixesTest {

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
    fun allNineLocalesContainNewStringsWithMatchingPlaceholders() {
        val requiredKeys = listOf(
            "chat_save_failed_detail",
            "common_open_link_failed",
            "settings_system_language",
            "settings_system_language_failed",
            "models_custom_url_publisher",
            "models_invalid_endpoint_url",
            "software_update_error_missing_version",
            "software_update_error_missing_build",
            "software_update_error_missing_artifact",
            "software_update_error_missing_artifact_kind",
            "software_update_error_missing_store_url",
            "software_update_error_missing_release_id",
            "software_update_error_unsupported_url_scheme",
            "scheduled_frequency_unsupported",
        )
        val localeDirs = listOf(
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
        val resRoot = listOf(
            File("src/main/res"),
            File("app/src/main/res"),
        ).first { it.isDirectory }

        for (dir in localeDirs) {
            val localeDir = File(resRoot, dir)
            assertTrue("Missing $localeDir", localeDir.isDirectory)
            val content = localeDir.listFiles { file -> file.isFile && file.extension == "xml" }
                .orEmpty()
                .joinToString("\n") { it.readText() }
            for (key in requiredKeys) {
                val pattern = Regex("""<string\s+name="$key">([^<]+)</string>""")
                val match = pattern.find(content)
                assertTrue("Missing key '$key' in $dir", match != null)
                val value = match!!.groupValues[1].trim()
                assertTrue("Blank value for '$key' in $dir", value.isNotEmpty())
                if (key == "chat_save_failed_detail") {
                    assertTrue(
                        "Expected %1\$s placeholder for '$key' in $dir",
                        value.contains("%1\$s"),
                    )
                }
            }
        }
    }
}

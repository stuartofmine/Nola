package com.nola.ui.screen.chat

import androidx.compose.ui.graphics.Color
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.ApplicationCommandEffect
import com.nola.domain.model.ModelInfo
import com.nola.domain.projection.CitationRange
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.projection.SourceLocation
import com.nola.ui.components.AndroidPermissionReasonLocalizer
import com.nola.ui.components.NolaColors
import com.nola.ui.screen.settings.AndroidDataTrustTier
import com.nola.ui.screen.settings.AndroidPiiRedactionMode
import com.nola.ui.screen.settings.AndroidSecurityPolicyCodec
import com.nola.ui.screen.settings.AndroidToolCapabilityDomain
import com.nola.ui.screen.settings.AndroidToolDomainDecision
import com.nola.ui.screen.settings.AndroidUnifiedPermissionProfile
import com.nola.ui.theme.DarkColors
import com.nola.ui.theme.LightColors
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import kotlinx.serialization.json.Json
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

    @Test
    fun permissionReasonLocalizerMatchesAllTenCanonicalRustPolicyReasons() {
        // 1. computer control (both canonical forms)
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_computer_control"),
            AndroidPermissionReasonLocalizer.match("computer control requires approval"),
        )
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_computer_control"),
            AndroidPermissionReasonLocalizer.match("workspace_auto profile requires approval for desktop control via computer"),
        )
        // 2. delete_file
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_delete_file"),
            AndroidPermissionReasonLocalizer.match("workspace_auto profile requires approval for delete_file"),
        )
        // 3. cautious overwrite
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_cautious_overwrite", "write_file", isToolArg = true),
            AndroidPermissionReasonLocalizer.match("cautious profile requires approval to overwrite existing file via write_file"),
        )
        // 4. cautious tool & approval required
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_cautious_tool", "bash", isToolArg = true),
            AndroidPermissionReasonLocalizer.match("cautious profile requires approval for bash"),
        )
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_cautious_tool", "edit_file", isToolArg = true),
            AndroidPermissionReasonLocalizer.match("approval required for edit_file"),
        )
        // 5. outside workspace
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_outside_workspace", "read_file", isToolArg = true),
            AndroidPermissionReasonLocalizer.match("workspace_auto profile requires approval for read_file outside workspace"),
        )
        // 6. mutating mcp tool
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_mutating_mcp", "github_create_issue", isToolArg = true),
            AndroidPermissionReasonLocalizer.match("workspace_auto profile requires approval for mutating mcp tool github_create_issue"),
        )
        // 7. network tool
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_network_tool", "web_fetch", isToolArg = true),
            AndroidPermissionReasonLocalizer.match("workspace_auto profile requires approval for network tool web_fetch"),
        )
        // 8. destructive git action
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_destructive_git", "git reset --hard", isToolArg = false),
            AndroidPermissionReasonLocalizer.match("workspace_auto profile requires approval for destructive git action 'git reset --hard'"),
        )
        // 9. dangerous shell command
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_dangerous_shell", "rm -rf /", isToolArg = false),
            AndroidPermissionReasonLocalizer.match("dangerous shell command (rm -rf /) requires approval"),
        )
        // 10. protected workspace metadata
        assertEquals(
            AndroidPermissionReasonLocalizer.Match("policy_reason_protected_metadata", ".git/hooks", isToolArg = false),
            AndroidPermissionReasonLocalizer.match("modifying protected workspace metadata '.git/hooks' requires approval"),
        )
        // Unrecognized reason returns null (safe fallback to raw text)
        assertNull(AndroidPermissionReasonLocalizer.match("some custom server message"))
        // High-risk detection covers dangerous shell, destructive git, protected metadata, delete_file
        assertTrue(AndroidPermissionReasonLocalizer.isHighRisk("bash", "", "dangerous shell command (rm -rf) requires approval"))
        assertTrue(AndroidPermissionReasonLocalizer.isHighRisk("delete_file", "Removing file"))
        assertFalse(AndroidPermissionReasonLocalizer.isHighRisk("web_search", "Searching docs"))
    }

    @Test
    fun securityPolicyCommandClassificationAndCodecRoundTrip() {
        assertTrue(ApplicationCommandEffect.isObservation(cmd("security_policy_get")))
        assertFalse(ApplicationCommandEffect.isObservation(cmd("security_policy_patch")))
        assertFalse(ApplicationCommandEffect.isObservation(cmd("security_policy_revoke_rule")))

        val snapshotJson = Json.parseToJsonElement(
            """
            {
              "schema_version": 1,
              "data_boundary": {
                "pii_redaction_mode": "always",
                "auto_recall_memory_default": true,
                "retrieval_default": { "enabled": false },
                "connection_trust_tiers": { "external:codex": "strict_isolated" },
                "connections": [
                  {
                    "id": "external:codex",
                    "display_name": "Codex",
                    "endpoint": "local://codex",
                    "is_local_or_lan": false,
                    "trust_tier": "controlled_cloud",
                    "pii_redacted": true
                  }
                ],
                "data_sources": [
                  {
                    "id": "ds-notes",
                    "name": "Personal Notes",
                    "kind": "local",
                    "privacy": "allow-cloud-context",
                    "default_enabled": true
                  }
                ]
              },
              "tool_policy": {
                "default_permission_profile": "cautious",
                "enable_local_dev_tools": false,
                "domain_policies": {
                  "files": "ask",
                  "shell": "deny",
                  "network": "allow",
                  "mcp": "ask",
                  "browser_desktop": "deny",
                  "external_agents": "allow"
                }
              },
              "saved_rules": {
                "permission_rules": [
                  {
                    "id": "rule:abc123",
                    "action": "allow",
                    "tool_pattern": "bash",
                    "resource_pattern": "git status*",
                    "enabled": true
                  }
                ],
                "bash_prefixes": ["git status", "cargo test"]
              }
            }
            """.trimIndent()
        )
        val decoded = AndroidSecurityPolicyCodec.decode(snapshotJson)!!
        assertEquals(AndroidPiiRedactionMode.Always, decoded.piiRedactionMode)
        assertTrue(decoded.autoRecallMemoryDefault)
        assertFalse(decoded.retrievalDefaultEnabled)
        assertEquals(AndroidDataTrustTier.StrictIsolated, decoded.connections.single().trustTier)
        assertTrue(decoded.dataSources.single().allowCloudContext)
        assertEquals(AndroidUnifiedPermissionProfile.Cautious, decoded.defaultPermissionProfile)
        assertFalse(decoded.enableLocalDevTools)
        assertEquals(AndroidToolDomainDecision.Deny, decoded.domainDecisions[AndroidToolCapabilityDomain.Shell])
        assertEquals(AndroidToolDomainDecision.Deny, decoded.domainDecisions[AndroidToolCapabilityDomain.BrowserDesktop])
        assertEquals("rule:abc123", decoded.savedRules.single().id)
        assertEquals(listOf("git status", "cargo test"), decoded.bashPrefixes)
        assertFalse(decoded.usingLocalFallback)
    }

    @Test
    fun allNineLocaleStringsXmlIncludePermissionsAndPolicyReasonKeysWithRealChineseCopy() {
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
        val requiredKeys = listOf(
            "permission_high_risk_badge",
            "permission_preview_copied",
            "policy_reason_computer_control",
            "policy_reason_delete_file",
            "policy_reason_cautious_overwrite",
            "policy_reason_cautious_tool",
            "policy_reason_outside_workspace",
            "policy_reason_mutating_mcp",
            "policy_reason_network_tool",
            "policy_reason_destructive_git",
            "policy_reason_dangerous_shell",
            "policy_reason_protected_metadata",
            "settings_permissions_and_data",
            "permissions_tab_data_boundary",
            "permissions_tab_tool_permissions",
            "permissions_tab_saved_rules",
            "permissions_tier_local_trusted",
            "permissions_tier_controlled_cloud",
            "permissions_tier_strict_isolated",
            "permissions_pii_auto",
            "permissions_pii_always",
            "permissions_pii_never",
            "permissions_profile_cautious",
            "permissions_profile_workspace_auto",
            "permissions_profile_allow_all",
            "permissions_domain_files",
            "permissions_domain_shell",
            "permissions_domain_network",
            "permissions_domain_mcp",
            "permissions_domain_browser_desktop",
            "permissions_domain_external_agents",
            "permissions_decision_allow",
            "permissions_decision_ask",
            "permissions_decision_deny",
            "permissions_revoke_rule",
            "permissions_clear_all_rules",
            "permissions_section_bash_prefixes",
        )
        val placeholderKeys = listOf(
            "policy_reason_cautious_overwrite",
            "policy_reason_cautious_tool",
            "policy_reason_outside_workspace",
            "policy_reason_mutating_mcp",
            "policy_reason_network_tool",
            "policy_reason_destructive_git",
            "policy_reason_dangerous_shell",
            "policy_reason_protected_metadata",
        )

        val enStrings = parseStringsXml(File(resDir, "values/strings.xml"))
        for (dir in nineLocaleDirs) {
            val file = File(resDir, "$dir/strings.xml")
            assertTrue("Missing $dir/strings.xml", file.isFile)
            val parsed = parseStringsXml(file)
            for (key in requiredKeys) {
                val value = parsed[key]
                assertTrue("Missing or blank string '$key' in $dir/strings.xml", !value.isNullOrBlank())
            }
            for (key in placeholderKeys) {
                val value = parsed[key].orEmpty()
                assertTrue("Missing %1\$s placeholder for '$key' in $dir/strings.xml: $value", value.contains("%1\$s"))
            }
        }

        val zhStrings = parseStringsXml(File(resDir, "values-zh/strings.xml"))
        val hanRegex = Regex("\\p{IsHan}")
        for (key in requiredKeys) {
            val zhVal = zhStrings[key].orEmpty()
            assertTrue(
                "Expected Simplified Chinese characters in values-zh/strings.xml for '$key', got: '$zhVal'",
                hanRegex.containsMatchIn(zhVal),
            )
            assertTrue(
                "Expected localized Chinese text (not raw English) for '$key' in values-zh/strings.xml",
                zhVal != enStrings[key],
            )
        }
    }

    @Test
    fun executionStageClassificationGroupingAndSummaryContracts() {
        assertEquals(AndroidExecutionStage.READING, AndroidExecutionStage.classifyTool("read_file"))
        assertEquals(AndroidExecutionStage.SEARCHING, AndroidExecutionStage.classifyTool("builtin.grep_search"))
        assertEquals(AndroidExecutionStage.EDITING, AndroidExecutionStage.classifyTool("edit_file"))
        assertEquals(AndroidExecutionStage.EDITING, AndroidExecutionStage.classifyTool("mcp:apply_patch"))
        assertEquals(AndroidExecutionStage.GIT, AndroidExecutionStage.classifyTool("git_status"))
        assertEquals(AndroidExecutionStage.GIT, AndroidExecutionStage.classifyTool("git_diff"))
        assertEquals(AndroidExecutionStage.COMMAND, AndroidExecutionStage.classifyTool("bash"))
        assertEquals(AndroidExecutionStage.COMMAND, AndroidExecutionStage.classifyTool("pty_exec"))
        assertEquals(AndroidExecutionStage.WEB, AndroidExecutionStage.classifyTool("web_search"))
        assertEquals(AndroidExecutionStage.WEB, AndroidExecutionStage.classifyTool("browser_navigate"))
        assertEquals(AndroidExecutionStage.MEMORY, AndroidExecutionStage.classifyTool("recall_memory"))
        assertEquals(AndroidExecutionStage.MEMORY, AndroidExecutionStage.classifyTool("knowledge_search"))
        assertEquals(AndroidExecutionStage.DELEGATING, AndroidExecutionStage.classifyTool("invoke_subagent"))
        assertEquals(AndroidExecutionStage.DELEGATING, AndroidExecutionStage.classifyTool("expert_delegate"))
        assertEquals(AndroidExecutionStage.COMPACTING, AndroidExecutionStage.classifyTool("context.compacted"))
        assertEquals(AndroidExecutionStage.COMPACTING, AndroidExecutionStage.classifyTool("compact_context"))
        assertEquals(AndroidExecutionStage.ANALYZING, AndroidExecutionStage.classifyTool("plan_step"))
        assertEquals(AndroidExecutionStage.WORKING, AndroidExecutionStage.classifyTool("custom_unknown_tool"))

        fun toolPart(
            id: String,
            cap: String,
            state: ConversationProjectionV1.ActivityState = ConversationProjectionV1.ActivityState.Completed,
        ) = ConversationProjectionV1.Part.Tool(
            partId = id,
            revision = 1L,
            toolCallId = "tc-$id",
            capabilityId = cap,
            executionSource = com.nola.domain.projection.ToolExecutionSource.Model,
            state = state,
            displayKey = null,
            input = buildJsonObject {},
            output = null,
            affectedResources = emptyList(),
            title = cap,
        )

        val parts = listOf(
            toolPart("p1", "read_file"),
            toolPart("p2", "view_file"),
            toolPart("p3", "grep_search"),
            toolPart("p4", "edit_file"),
            toolPart("p5", "git_diff"),
            toolPart("p6", "bash", state = ConversationProjectionV1.ActivityState.Running),
        )

        // Consecutive same-stage parts group together while preserving canonical order.
        val groups = groupActivityPartsByStage(parts)
        assertEquals(5, groups.size)
        assertEquals(AndroidExecutionStage.READING, groups[0].stage)
        assertEquals(listOf("p1", "p2"), groups[0].parts.map { it.partId })
        assertEquals(AndroidExecutionStage.SEARCHING, groups[1].stage)
        assertEquals(listOf("p3"), groups[1].parts.map { it.partId })
        assertEquals(AndroidExecutionStage.EDITING, groups[2].stage)
        assertEquals(listOf("p4"), groups[2].parts.map { it.partId })
        assertEquals(AndroidExecutionStage.GIT, groups[3].stage)
        assertEquals(listOf("p5"), groups[3].parts.map { it.partId })
        assertEquals(AndroidExecutionStage.COMMAND, groups[4].stage)
        assertEquals(listOf("p6"), groups[4].parts.map { it.partId })

        // Active live stage tracks the running tool; during inter-tool gaps (all completed, live),
        // stays anchored on the most recent concrete tool stage (COMMAND), not generic ANALYZING.
        assertEquals(AndroidExecutionStage.COMMAND, activeExecutionStage(parts, isLive = true))
        val allDone = parts.map { it.copy(state = ConversationProjectionV1.ActivityState.Completed) }
        assertEquals(AndroidExecutionStage.COMMAND, activeExecutionStage(allDone, isLive = true))
        assertEquals(
            com.nola.R.string.execution_stage_command_live,
            resolveLiveExecutionNarrativeResId(allDone, isLive = true, hasStreamingText = false),
        )
        assertEquals(
            com.nola.R.string.execution_stage_drafting_reply_live,
            resolveLiveExecutionNarrativeResId(allDone, isLive = true, hasStreamingText = true),
        )

        // Completed summary aggregates counts by stage in first-appearance order and always preserves COMPACTING.
        val withCompaction = allDone + toolPart("p7", "context.compacted")
        val summary = summarizeCompletedStageCounts(withCompaction, maxStages = 3)
        assertEquals(3, summary.size)
        assertTrue(
            "Expected COMPACTING to always be preserved in summarizeCompletedStageCounts, got: $summary",
            summary.any { it.first == AndroidExecutionStage.COMPACTING && it.second == 1 },
        )
        assertEquals(AndroidExecutionStage.READING to 2, summary[0])
        assertEquals(AndroidExecutionStage.SEARCHING to 1, summary[1])
    }

    @Test
    fun contextDonutBreakdownAndCacheHitRateContracts() {
        val usage = com.nola.domain.model.ContextUsage(
            totalTokens = 43_000,
            maxTokens = 256_000,
            usagePercent = 16.8f,
            breakdown = com.nola.domain.model.ContextBreakdown(
                messages = 25_000,
                sessionMemory = 3_000,
                longTermMemory = 2_000,
                userPreferences = 1_000,
                mcpTools = 6_000,
                uploadedSkills = 2_000,
                uploadedDocuments = 1_000,
                dataSources = 500,
                scaffold = 2_500,
            ),
            cachedInputTokens = 30_100,
            cacheHitRateBps = 7_000,
        )
        val donut = computeContextDonutBreakdown(usage)
        assertEquals(3_500, donut.systemTokens)
        assertEquals(8_500, donut.toolsTokens)
        assertEquals(6_000, donut.memoryTokens)
        assertEquals(25_000, donut.historyTokens)
        assertEquals(213_000, donut.remainingTokens)
        assertEquals("43k", compactContextTokenCount(43_000))
        assertEquals("256k", compactContextTokenCount(256_000))
        assertEquals("1.2M", compactContextTokenCount(1_200_000))
        assertEquals(70.0, resolvePromptCacheHitRatePercent(usage)!!, 0.01)

        // Fallback when breakdown fields are all zero but totalTokens > 0
        val fallbackUsage = com.nola.domain.model.ContextUsage(
            totalTokens = 12_000,
            maxTokens = 100_000,
            usagePercent = 12.0f,
            breakdown = com.nola.domain.model.ContextBreakdown(),
        )
        val fallbackDonut = computeContextDonutBreakdown(fallbackUsage)
        assertEquals(12_000, fallbackDonut.historyTokens)
        assertEquals(88_000, fallbackDonut.remainingTokens)
        assertNull(resolvePromptCacheHitRatePercent(fallbackUsage))

        // Unreported (cacheRead == 0 && input == 0) must return null, NOT 0.0
        val unreportedZero = com.nola.domain.model.ContextUsage(
            totalTokens = 0,
            maxTokens = 100_000,
            usagePercent = 0f,
            breakdown = com.nola.domain.model.ContextBreakdown(),
            cachedInputTokens = 0,
            cacheHitRateBps = 0,
            cacheReportedRequests = 0L,
        )
        assertNull(resolvePromptCacheHitRatePercent(unreportedZero))

        // Reported 0% cache hit (input > 0, cachedInputTokens == 0) returns 0.0
        val reportedZeroHit = com.nola.domain.model.ContextUsage(
            totalTokens = 10_000,
            maxTokens = 100_000,
            usagePercent = 10f,
            breakdown = com.nola.domain.model.ContextBreakdown(),
            cachedInputTokens = 0,
        )
        assertEquals(0.0, resolvePromptCacheHitRatePercent(reportedZeroHit)!!, 0.01)

        // Computed from (cacheRead / input) * 100.0 whenever input > 0
        val computedRatio = com.nola.domain.model.ContextUsage(
            totalTokens = 10_000,
            maxTokens = 100_000,
            usagePercent = 10f,
            breakdown = com.nola.domain.model.ContextBreakdown(),
            cachedInputTokens = 4_250,
        )
        assertEquals(42.5, resolvePromptCacheHitRatePercent(computedRatio)!!, 0.01)
    }

    @Test
    fun allNineLocaleStringsXmlIncludeWave2ContextDonutAndExecutionStageKeysWithRealChineseCopy() {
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
        val requiredKeys = listOf(
            "context_segment_system",
            "context_segment_tools",
            "context_segment_memory",
            "context_segment_history",
            "context_segment_remaining",
            "chat_cache_hit_rate_title",
            "chat_cache_hit_ratio_format",
            "chat_cache_no_data",
            "execution_steps_count",
            "execution_stage_exploring_live",
            "execution_stage_editing_live",
            "execution_stage_command_live",
            "execution_stage_web_live",
            "execution_stage_memory_live",
            "execution_stage_delegating_live",
            "execution_stage_analyzing_live",
            "execution_stage_working_live",
            "execution_stage_exploring_done",
            "execution_stage_editing_done",
            "execution_stage_command_done",
            "execution_stage_web_done",
            "execution_stage_memory_done",
            "execution_stage_delegating_done",
            "execution_stage_analyzing_done",
            "execution_stage_working_done",
            "execution_stage_exploring_header",
            "execution_stage_editing_header",
            "execution_stage_command_header",
            "execution_stage_web_header",
            "execution_stage_memory_header",
            "execution_stage_delegating_header",
            "execution_stage_analyzing_header",
            "execution_stage_working_header",
            "execution_stage_reading_live",
            "execution_stage_searching_live",
            "execution_stage_git_live",
            "execution_stage_compacting_live",
            "execution_stage_drafting_reply_live",
            "execution_stage_reading_done",
            "execution_stage_searching_done",
            "execution_stage_git_done",
            "execution_stage_compacting_done",
            "execution_stage_reading_header",
            "execution_stage_searching_header",
            "execution_stage_git_header",
            "execution_stage_compacting_header",
        )
        val intPlaceholderKeys = listOf(
            "execution_steps_count",
            "execution_stage_exploring_done",
            "execution_stage_editing_done",
            "execution_stage_command_done",
            "execution_stage_web_done",
            "execution_stage_memory_done",
            "execution_stage_delegating_done",
            "execution_stage_analyzing_done",
            "execution_stage_working_done",
            "execution_stage_reading_done",
            "execution_stage_searching_done",
            "execution_stage_git_done",
            "execution_stage_compacting_done",
        )

        val enStrings = parseStringsXml(File(resDir, "values/strings.xml"))
        for (dir in nineLocaleDirs) {
            val file = File(resDir, "$dir/strings.xml")
            assertTrue("Missing $dir/strings.xml", file.isFile)
            val parsed = parseStringsXml(file)
            for (key in requiredKeys) {
                val value = parsed[key]
                assertTrue("Missing or blank string '$key' in $dir/strings.xml", !value.isNullOrBlank())
            }
            for (key in intPlaceholderKeys) {
                val value = parsed[key].orEmpty()
                assertTrue("Missing %1\$d placeholder for '$key' in $dir/strings.xml: $value", value.contains("%1\$d"))
            }
            val ratioFmt = parsed["chat_cache_hit_ratio_format"].orEmpty()
            assertTrue(
                "Missing %1\$s / %2\$s placeholders for chat_cache_hit_ratio_format in $dir/strings.xml: $ratioFmt",
                ratioFmt.contains("%1\$s") && ratioFmt.contains("%2\$s"),
            )
        }

        val zhStrings = parseStringsXml(File(resDir, "values-zh/strings.xml"))
        val hanRegex = Regex("\\p{IsHan}")
        for (key in requiredKeys) {
            val zhVal = zhStrings[key].orEmpty()
            assertTrue(
                "Expected Simplified Chinese characters in values-zh/strings.xml for '$key', got: '$zhVal'",
                hanRegex.containsMatchIn(zhVal),
            )
            assertTrue(
                "Expected localized Chinese text (not raw English) for '$key' in values-zh/strings.xml",
                zhVal != enStrings[key],
            )
        }
    }
}

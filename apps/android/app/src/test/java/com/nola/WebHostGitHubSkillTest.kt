// SPDX-License-Identifier: Apache-2.0
package com.nola

import com.nola.data.remote.api.extractGitHubSkillErrorMessage
import com.nola.data.remote.api.parseGitHubSkillInstallResult
import com.nola.data.remote.api.parseGitHubSkillSearchResults
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WebHostGitHubSkillTest {
    private val json = Json { ignoreUnknownKeys = true }

    @Test
    fun parseSearchResultsHandlesNullDescriptionsAndEmptyEntries() {
        val raw = json.parseToJsonElement(
            """
            {
              "ok": true,
              "query": "audit",
              "count": 2,
              "results": [
                {
                  "repo": "nola/security-audit-skill",
                  "description": "Security audit workflow",
                  "stars": 128,
                  "url": "https://github.com/nola/security-audit-skill",
                  "default_branch": "main",
                  "updated_at": "2026-01-15T10:00:00Z"
                },
                {
                  "repo": "acme/minimal-skill",
                  "description": null,
                  "stars": 3,
                  "url": "https://github.com/acme/minimal-skill"
                },
                {
                  "repo": "",
                  "description": "ignored blank repo",
                  "stars": 0
                }
              ]
            }
            """.trimIndent()
        ) as JsonObject

        val results = parseGitHubSkillSearchResults(raw)
        assertEquals(2, results.size)
        assertEquals("nola/security-audit-skill", results[0].repo)
        assertEquals("Security audit workflow", results[0].description)
        assertEquals(128, results[0].stars)
        assertEquals("acme/minimal-skill", results[1].repo)
        assertNull(results[1].description)
        assertEquals(3, results[1].stars)
    }

    @Test
    fun parseInstallResultExtractsInstalledPayload() {
        val raw = json.parseToJsonElement(
            """
            {
              "ok": true,
              "installed": {
                "name": "security-audit",
                "load_name": "security-audit",
                "description": "Security audit workflow",
                "repo": "nola/security-audit-skill",
                "branch": "main",
                "skill_path": "SKILL.md",
                "raw_url": "https://raw.githubusercontent.com/nola/security-audit-skill/main/SKILL.md",
                "path": "/workspace/.nola/skills/security-audit/SKILL.md",
                "base_directory": "/workspace/.nola/skills/security-audit",
                "manifest_loaded": true
              }
            }
            """.trimIndent()
        ) as JsonObject

        val installed = parseGitHubSkillInstallResult(raw)
        assertEquals("security-audit", installed.name)
        assertEquals("nola/security-audit-skill", installed.repo)
        assertEquals("SKILL.md", installed.skillPath)
        assertTrue(installed.manifestLoaded)
    }

    @Test
    fun extractGitHubSkillErrorMessageSurfacesExactBackendMessage() {
        val wrapped =
            """WebHost v2 rejected skills/github/install (400): {"ok":false,"error":"invalid_source","message":"missing 'source' (owner/repo or https://github.com/...)"}"""
        assertEquals(
            "missing 'source' (owner/repo or https://github.com/...)",
            extractGitHubSkillErrorMessage(wrapped),
        )

        val networkDenied =
            """WebHost v2 GET skills/github/search?q=audit&limit=10 failed (403): {"ok":false,"error":"network_denied","message":"github_skill blocked by network policy"}"""
        assertEquals(
            "github_skill blocked by network policy",
            extractGitHubSkillErrorMessage(networkDenied),
        )

        val errorOnly = """{"ok":false,"error":"rate_limited"}"""
        assertEquals("rate_limited", extractGitHubSkillErrorMessage(errorOnly))

        assertEquals("Connection refused", extractGitHubSkillErrorMessage("Connection refused"))
        assertNull(extractGitHubSkillErrorMessage("   "))
    }
}

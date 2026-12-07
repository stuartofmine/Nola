// SPDX-License-Identifier: Apache-2.0
package com.nola.domain.model

import com.nola.data.local.ConversationRuntimeSnapshotDecoder
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ReplyAttributionTest {

    @Test
    fun parsesCanonicalSnakeCaseReplyAttribution() {
        val raw = """
            {
              "id": "msg-1",
              "role": "assistant",
              "content": "Review complete",
              "reply_attribution": {
                "kind": "expert_via_external",
                "expert_id": "exp-arch",
                "expert_name": "Architecture Reviewer",
                "backend_id": "claude_code",
                "backend_name": null,
                "model_id": "claude-sonnet-4"
              }
            }
        """.trimIndent()
        val parsed = ReplyAttribution.parseFromMessageJson(Json.parseToJsonElement(raw).jsonObject)
        assertEquals(ReplyAttribution.KIND_EXPERT_VIA_EXTERNAL, parsed.kind)
        assertTrue(parsed.isExpertViaExternal)
        assertFalse(parsed.isNola)
        assertEquals("exp-arch", parsed.expertId)
        assertEquals("Architecture Reviewer", parsed.expertName)
        assertEquals("claude_code", parsed.backendId)
        assertEquals("Claude Code", parsed.displayBackendName)
        assertEquals("claude-sonnet-4", parsed.modelId)
    }

    @Test
    fun parsesCamelCaseReplyAttribution() {
        val raw = """
            {
              "id": "msg-2",
              "replyAttribution": {
                "kind": "external_agent",
                "backendId": "codex",
                "modelId": "gpt-5-codex"
              }
            }
        """.trimIndent()
        val parsed = ReplyAttribution.parseOptionalFromMessageJson(Json.parseToJsonElement(raw).jsonObject)
        assertNotNull(parsed)
        assertEquals(ReplyAttribution.KIND_EXTERNAL_AGENT, parsed!!.kind)
        assertTrue(parsed.isExternalAgent)
        assertEquals("Codex", parsed.displayBackendName)
        assertEquals("gpt-5-codex", parsed.modelId)
    }

    @Test
    fun mapsKnownBackendIdsToDisplayNames() {
        assertEquals("Codex", ReplyAttribution.displayNameForBackend("codex"))
        assertEquals("Antigravity", ReplyAttribution.displayNameForBackend("antigravity"))
        assertEquals("Claude Code", ReplyAttribution.displayNameForBackend("claude_code"))
        assertEquals("OpenCode", ReplyAttribution.displayNameForBackend("opencode"))
        assertEquals("CustomAgent", ReplyAttribution.displayNameForBackend("CustomAgent"))
        assertNull(ReplyAttribution.displayNameForBackend("nola"))
        assertNull(ReplyAttribution.displayNameForBackend("   "))
        assertNull(ReplyAttribution.displayNameForBackend(null))

        val explicitOverride = ReplyAttribution(
            kind = ReplyAttribution.KIND_EXTERNAL_AGENT,
            backendId = "codex",
            backendName = "Codex CLI",
        )
        assertEquals("Codex CLI", explicitOverride.displayBackendName)
    }

    @Test
    fun derivesAttributionFromLegacyFieldsWhenAbsent() {
        val expertOnly = ReplyAttribution.parseFromMessageJson(
            Json.parseToJsonElement("""{"expert_name": "Rust Expert", "model_id": "gpt-5"}""").jsonObject,
        )
        assertEquals(ReplyAttribution.KIND_EXPERT, expertOnly.kind)
        assertTrue(expertOnly.isExpert)
        assertEquals("Rust Expert", expertOnly.expertName)
        assertNull(expertOnly.displayBackendName)
        assertEquals("gpt-5", expertOnly.modelId)

        val externalOnly = ReplyAttribution.parseFromMessageJson(
            Json.parseToJsonElement("""{"execution_backend": "opencode", "model": "o3"}""").jsonObject,
        )
        assertEquals(ReplyAttribution.KIND_EXTERNAL_AGENT, externalOnly.kind)
        assertTrue(externalOnly.isExternalAgent)
        assertEquals("opencode", externalOnly.backendId)
        assertEquals("OpenCode", externalOnly.displayBackendName)
        assertEquals("o3", externalOnly.modelId)

        val both = ReplyAttribution.parseFromMessageJson(
            Json.parseToJsonElement(
                """{"expert_id": "exp-1", "expert_name": "Security Auditor", "execution_backend": "antigravity"}""",
            ).jsonObject,
        )
        assertEquals(ReplyAttribution.KIND_EXPERT_VIA_EXTERNAL, both.kind)
        assertTrue(both.isExpertViaExternal)
        assertEquals("exp-1", both.expertId)
        assertEquals("Security Auditor", both.expertName)
        assertEquals("Antigravity", both.displayBackendName)

        val plainNola = ReplyAttribution.parseFromMessageJson(
            Json.parseToJsonElement("""{"execution_backend": "nola"}""").jsonObject,
        )
        assertEquals(ReplyAttribution.KIND_NOLA, plainNola.kind)
        assertTrue(plainNola.isNola)
        assertNull(
            ReplyAttribution.parseOptionalFromMessageJson(
                Json.parseToJsonElement("""{"execution_backend": "nola"}""").jsonObject,
            ),
        )
    }

    @Test
    fun decodesLiveTurnReplyAttributionInRuntimeSnapshot() {
        val raw = """
            {
              "schema_version": 1,
              "conversation_id": "conv-attr-1",
              "revision": 2,
              "phase": "running",
              "active_run_id": "run-1",
              "live_turn": {
                "run_id": "run-1",
                "model": "gpt-5-codex",
                "text": "Working...",
                "reasoning": "",
                "started_at_ms": 1700000000000,
                "updated_at_ms": 1700000000500,
                "reply_attribution": {
                  "kind": "external_agent",
                  "backend_id": "codex",
                  "model_id": "gpt-5-codex"
                }
              },
              "pending_interactions": [],
              "control": {},
              "updated_at_ms": 1700000000500
            }
        """.trimIndent()
        val snap = ConversationRuntimeSnapshotDecoder.decode(
            "conv-attr-1",
            Json.parseToJsonElement(raw),
        )
        val attr = snap.liveTurn?.replyAttribution
        assertNotNull(attr)
        assertEquals(ReplyAttribution.KIND_EXTERNAL_AGENT, attr!!.kind)
        assertEquals("Codex", attr.displayBackendName)
        assertEquals("gpt-5-codex", attr.modelId)
    }
}

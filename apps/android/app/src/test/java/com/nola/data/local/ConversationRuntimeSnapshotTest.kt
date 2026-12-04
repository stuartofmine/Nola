// SPDX-License-Identifier: Apache-2.0
package com.nola.data.local

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ConversationRuntimeSnapshotTest {
    @Test
    fun decodesRustRuntimeSnapshotAndPreservesFifoInteractions() {
        val raw = """
            {
              "schema_version": 1,
              "conversation_id": "conv-android-1",
              "revision": 5,
              "phase": "waiting_interaction",
              "active_run_id": "run-7",
              "live_turn": {
                "run_id": "run-7",
                "model": "gpt-5",
                "text": "Streaming...",
                "reasoning": "Thinking...",
                "started_at_ms": 1700000000000,
                "updated_at_ms": 1700000001000
              },
              "pending_interactions": [
                {
                  "kind": "approval",
                  "request_id": "zzz-first",
                  "conversation_id": "conv-android-1",
                  "tool_name": "bash",
                  "reason": "Run build"
                },
                {
                  "kind": "user_question",
                  "request_id": "q-1",
                  "conversation_id": "conv-android-1",
                  "question": "Continue?",
                  "options": ["Yes", "No"]
                },
                {
                  "kind": "approval",
                  "request_id": "aaa-second",
                  "conversation_id": "conv-android-1",
                  "tool_name": "write_file",
                  "reason": "Save file"
                }
              ],
              "control": {
                "draft_text": "Android draft",
                "permission_profile": "allow_all",
                "plan_mode": true,
                "projection_cursor": 33,
                "model_override": "gpt-5",
                "reasoning_effort": "medium",
                "updated_at_ms": 1700000001000
              },
              "updated_at_ms": 1700000001000
            }
        """.trimIndent()
        val snap = ConversationRuntimeSnapshotDecoder.decode(
            "conv-android-1",
            Json.parseToJsonElement(raw),
        )
        assertEquals(1, snap.schemaVersion)
        assertEquals("conv-android-1", snap.conversationId)
        assertEquals(5L, snap.revision)
        assertEquals(ConversationPhase.WAITING_INTERACTION, snap.phase)
        assertEquals("Streaming...", snap.liveTurn?.text)
        assertEquals("Android draft", snap.control.draftText)
        assertEquals("allow_all", snap.control.permissionProfile)
        assertTrue(snap.control.planMode)
        assertEquals(33L, snap.control.projectionCursor)
        assertEquals(listOf("zzz-first", "aaa-second"), snap.pendingApprovals().map { it.requestId })
        assertEquals(listOf("q-1"), snap.pendingQuestions().map { it.requestId })
    }

    @Test
    fun readOnlyClassificationCoversRuntimeSnapshotAndControlGet() {
        assertTrue(ApplicationCommandEffect.isObservation(buildJsonObject {
            put("type", "context")
            put("command", buildJsonObject { put("type", "prepare_maintenance") })
        }))
        assertTrue(
            ApplicationCommandEffect.isObservation(
                buildJsonObject {
                    put("type", "conversation_runtime_snapshot")
                    put("conversation_id", "conv-1")
                },
            ),
        )
        assertTrue(
            ApplicationCommandEffect.isObservation(
                buildJsonObject {
                    put("type", "conversation_control_get")
                    put("conversation_id", "conv-1")
                },
            ),
        )
    }
}

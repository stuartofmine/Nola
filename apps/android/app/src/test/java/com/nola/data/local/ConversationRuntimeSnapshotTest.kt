// SPDX-License-Identifier: Apache-2.0
package com.nola.data.local

import com.nola.core.ErrorCategory
import com.nola.core.RecoveryAction
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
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
              "background_tasks": [
                {
                  "id": "task-bg-1",
                  "title": "Index workspace",
                  "role": "research",
                  "status": "running",
                  "kind": "subagent",
                  "summary": "Scanning files",
                  "active_tool": "grep",
                  "steps": 3,
                  "parent_task_id": "parent-1",
                  "child_session_id": "child-1",
                  "worktree_path": "/tmp/wt",
                  "branch": "feat/test",
                  "updated_at_ms": 1700000001500
                }
              ],
              "last_error": "Rate limited",
              "last_error_detail": {
                "schema_version": 1,
                "code": "rate_limited",
                "category": "rate_limit",
                "retryable": true,
                "recovery_action": "wait_and_retry",
                "user_message": "Too many requests",
                "retry_after_ms": 5000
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
        assertEquals(1, snap.backgroundTasks.size)
        val task = snap.backgroundTasks.first()
        assertEquals("task-bg-1", task.id)
        assertEquals("Index workspace", task.title)
        assertEquals("research", task.role)
        assertEquals("running", task.status)
        assertEquals("subagent", task.kind)
        assertEquals("Scanning files", task.summary)
        assertEquals("grep", task.activeTool)
        assertEquals(3, task.steps)
        assertEquals("parent-1", task.parentTaskId)
        assertEquals("child-1", task.childSessionId)
        assertEquals("/tmp/wt", task.worktreePath)
        assertEquals("feat/test", task.branch)
        assertEquals(1700000001500L, task.updatedAtMs)
        assertEquals("Rate limited", snap.lastError)
        assertNotNull(snap.lastErrorDetail)
        assertEquals("rate_limited", snap.lastErrorDetail?.code)
        assertEquals(ErrorCategory.RATE_LIMIT, snap.lastErrorDetail?.category)
        assertEquals(RecoveryAction.WAIT_AND_RETRY, snap.lastErrorDetail?.recoveryAction)
        assertEquals(5000L, snap.lastErrorDetail?.retryAfterMs)
    }

    @Test
    fun controlPatchEncodesTriStateNullClearing() {
        val clearObj = ConversationControlPatch(
            planMode = true,
            clearModelOverride = true,
            clearReasoningEffort = true,
        ).toJsonObject()
        assertEquals("true", clearObj["plan_mode"]?.jsonPrimitive?.content)
        assertEquals(JsonNull, clearObj["model_override"])
        assertEquals(JsonNull, clearObj["reasoning_effort"])
        assertFalse(clearObj.containsKey("draft_text"))

        val omitObj = ConversationControlPatch(planMode = false).toJsonObject()
        assertEquals("false", omitObj["plan_mode"]?.jsonPrimitive?.content)
        assertFalse(omitObj.containsKey("model_override"))
        assertFalse(omitObj.containsKey("reasoning_effort"))

        val setObj = ConversationControlPatch(
            modelOverride = "gpt-5",
            reasoningEffort = "high",
        ).toJsonObject()
        assertEquals("gpt-5", setObj["model_override"]?.jsonPrimitive?.content)
        assertEquals("high", setObj["reasoning_effort"]?.jsonPrimitive?.content)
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

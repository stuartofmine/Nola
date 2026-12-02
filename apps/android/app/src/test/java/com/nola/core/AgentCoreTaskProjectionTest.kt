// SPDX-License-Identifier: Apache-2.0
package com.nola.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AgentCoreTaskProjectionTest {
    private val json = Json { ignoreUnknownKeys = true }

    @Test
    fun decodesConcurrentDurableTasksAcrossTerminalAndActiveStatesWithoutRunResult() {
        val payload = json.parseToJsonElement(
            """
            {
              "revision": 4,
              "order": ["t-run", "t-done", "t-stop", "t-int", "t-wait", "t-exec"],
              "tasks": {
                "t-run": {
                  "id": "t-run",
                  "owner_session_id": "conv-1",
                  "owner_turn_id": "turn-1",
                  "kind": "agent",
                  "state": "running",
                  "title": "Backend Refactor",
                  "expert_name": "Coder",
                  "progress": 0.45,
                  "current_step": "Updating Rust handlers",
                  "lineage": { "child_session_id": "child-1" }
                },
                "t-done": {
                  "id": "t-done",
                  "owner_session_id": "conv-1",
                  "owner_turn_id": "turn-1",
                  "kind": "agent",
                  "state": "completed",
                  "title": "Schema Audit",
                  "current_step": "Verified migration SQL",
                  "lineage": { "child_session_id": "child-2" }
                },
                "t-stop": {
                  "id": "t-stop",
                  "owner_session_id": "conv-1",
                  "owner_turn_id": "turn-1",
                  "kind": "agent",
                  "state": "stopped",
                  "lineage": { "title": "Stopped Lint Worker", "parent_task_id": "t-run" }
                },
                "t-int": {
                  "id": "t-int",
                  "owner_session_id": "conv-1",
                  "owner_turn_id": "turn-1",
                  "kind": "agent",
                  "state": "interrupted",
                  "expert_name": "Test Runner",
                  "current_step": "Interrupted on timeout"
                },
                "t-wait": {
                  "id": "t-wait",
                  "owner_session_id": "conv-1",
                  "owner_turn_id": "turn-1",
                  "kind": "agent",
                  "state": "waiting",
                  "current_step": "Awaiting approval"
                },
                "t-exec": {
                  "id": "t-exec",
                  "owner_session_id": "conv-1",
                  "owner_turn_id": "turn-1",
                  "kind": "agent",
                  "state": "in_progress",
                  "current_step": "Building release bundle"
                }
              }
            }
            """.trimIndent(),
        )

        val projection = decodeAgentCoreTaskProjection(payload, "conv-1")
        assertNotNull("Projection must not collapse to null on completed/stopped/interrupted tasks", projection)
        projection!!
        assertEquals(6, projection.orderedTasks.size)
        assertEquals(listOf("t-run", "t-done", "t-stop", "t-int", "t-wait", "t-exec"), projection.order)

        assertEquals(AgentCoreTaskState.Running, projection.tasks["t-run"]?.state)
        assertEquals("Backend Refactor", projection.tasks["t-run"]?.displayTitle)
        assertEquals("Coder", projection.tasks["t-run"]?.expertName)
        assertEquals(0.45, projection.tasks["t-run"]?.progress)

        assertEquals(AgentCoreTaskState.Completed, projection.tasks["t-done"]?.state)
        assertTrue(projection.tasks["t-done"]!!.hasValidResultShape)
        assertEquals("Schema Audit", projection.tasks["t-done"]?.displayTitle)

        assertEquals(AgentCoreTaskState.Cancelled, projection.tasks["t-stop"]?.state)
        assertEquals("Stopped Lint Worker", projection.tasks["t-stop"]?.displayTitle)
        assertEquals("t-run", projection.tasks["t-stop"]?.lineage?.parentTaskId)

        assertEquals(AgentCoreTaskState.Failed, projection.tasks["t-int"]?.state)
        assertEquals("Test Runner", projection.tasks["t-int"]?.displayTitle)

        assertEquals(AgentCoreTaskState.Waiting, projection.tasks["t-wait"]?.state)
        assertEquals("Awaiting approval", projection.tasks["t-wait"]?.displayTitle)

        assertEquals(AgentCoreTaskState.Running, projection.tasks["t-exec"]?.state)
        assertEquals(AgentCoreTaskState.Running, AgentCoreTaskState.fromWireValue("executing"))
    }

    @Test
    fun decodesBothJsonArrayAndJsonObjectTasksPayloadsAndFiltersMalformedEntries() {
        val arrayPayload = json.parseToJsonElement(
            """
            {
              "session_id": "conv-42",
              "revision": 2,
              "tasks": [
                {
                  "id": "sub-1",
                  "owner_session_id": "",
                  "owner_turn_id": "turn-1",
                  "kind": "agent",
                  "state": "executing",
                  "title": "Primary Worker",
                  "current_step": "Indexing repository"
                },
                {
                  "id": "sub-2",
                  "owner_session_id": "conv-42",
                  "owner_turn_id": "turn-1",
                  "kind": "agent",
                  "state": "completed",
                  "expert_name": "Reviewer",
                  "current_step": "Diff checked"
                },
                {
                  "id": "sub-bad-state",
                  "owner_session_id": "conv-42",
                  "owner_turn_id": "turn-1",
                  "kind": "agent",
                  "state": "totally_unknown_state"
                },
                {
                  "id": "sub-foreign",
                  "owner_session_id": "other-session",
                  "owner_turn_id": "turn-9",
                  "kind": "agent",
                  "state": "running"
                }
              ]
            }
            """.trimIndent(),
        )

        val projection = decodeAgentCoreTaskProjection(arrayPayload, "core-session-99")
        assertNotNull("Array payload should decode and skip malformed/foreign entries", projection)
        projection!!
        assertEquals(listOf("sub-1", "sub-2"), projection.order)
        assertEquals(AgentCoreTaskState.Running, projection.tasks["sub-1"]?.state)
        assertEquals("Primary Worker", projection.tasks["sub-1"]?.displayTitle)
        assertEquals(AgentCoreTaskState.Completed, projection.tasks["sub-2"]?.state)
        assertEquals("Reviewer", projection.tasks["sub-2"]?.displayTitle)
    }

    @Test
    fun rejectsMalformedRunResultWhileAllowingAbsentRunResultOnCompletedDurableAgent() {
        val malformedRunResult = json.parseToJsonElement("""{"result_id":"bad"}""").jsonObject
        val malformedTask = AgentCoreTaskHandle(
            id = "t-malformed",
            ownerSessionId = "conv-1",
            ownerTurnId = "turn-1",
            kind = AgentCoreTaskKind.Agent,
            state = AgentCoreTaskState.Completed,
            durability = AgentCoreTaskDurability(runResult = malformedRunResult),
        )
        assertFalse(malformedTask.hasValidResultShape)

        val sealedWithoutResult = AgentCoreTaskHandle(
            id = "t-sealed",
            ownerSessionId = "conv-1",
            ownerTurnId = "turn-1",
            kind = AgentCoreTaskKind.Agent,
            state = AgentCoreTaskState.Sealed,
        )
        assertFalse(sealedWithoutResult.hasValidResultShape)

        val completedWithoutResult = AgentCoreTaskHandle(
            id = "t-ok",
            ownerSessionId = "conv-1",
            ownerTurnId = "turn-1",
            kind = AgentCoreTaskKind.Agent,
            state = AgentCoreTaskState.Completed,
        )
        assertTrue(completedWithoutResult.hasValidResultShape)
    }

    @Test
    fun stressDecodesSixMixedStateHarnessesAcrossObjectAndArrayWireShapes() {
        val objectPayload = json.parseToJsonElement(
            """
            {
              "session_id": "conv-stress",
              "revision": 19,
              "order": [
                "h-root",
                "h-child",
                "h-grandchild",
                "h-wait",
                "h-int",
                "h-done",
                "h-malformed",
                "h-foreign"
              ],
              "tasks": {
                "h-root": {
                  "id": "h-root",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "running",
                  "title": "Root Coordinator",
                  "progress": 0.25,
                  "current_step": "Orchestrating sub-harnesses",
                  "lineage": { "child_session_id": "sess-root" }
                },
                "h-child": {
                  "id": "h-child",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "in_progress",
                  "title": "Backend Worker",
                  "progress": 0.6,
                  "current_step": "Patching runtime state",
                  "lineage": { "parent_task_id": "h-root", "child_session_id": "sess-child" }
                },
                "h-grandchild": {
                  "id": "h-grandchild",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "executing",
                  "title": "SQLite Migration Worker",
                  "progress": 0.85,
                  "current_step": "Running schema verification",
                  "lineage": { "parent_task_id": "h-child", "child_session_id": "sess-grandchild" }
                },
                "h-wait": {
                  "id": "h-wait",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "waiting",
                  "title": "Approval Gate",
                  "progress": 0.5,
                  "current_step": "Waiting for shell approval",
                  "lineage": { "parent_task_id": "h-root" }
                },
                "h-int": {
                  "id": "h-int",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "interrupted",
                  "expert_name": "Fuzz Harness",
                  "progress": 0.4,
                  "current_step": "Interrupted by watchdog",
                  "lineage": { "parent_task_id": "h-root" }
                },
                "h-done": {
                  "id": "h-done",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "completed",
                  "title": "Contract Verifier",
                  "progress": 1.0,
                  "current_step": "All contracts passed",
                  "lineage": { "parent_task_id": "h-child", "child_session_id": "sess-done" }
                },
                "h-malformed": {
                  "id": "h-malformed",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "corrupted_unknown_state"
                },
                "h-foreign": {
                  "id": "h-foreign",
                  "owner_session_id": "other-foreign-session",
                  "owner_turn_id": "turn-99",
                  "kind": "agent",
                  "state": "running",
                  "title": "Foreign Harness"
                }
              }
            }
            """.trimIndent(),
        )

        val arrayPayload = json.parseToJsonElement(
            """
            {
              "session_id": "conv-stress",
              "revision": 19,
              "tasks": [
                {
                  "id": "h-root",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "running",
                  "title": "Root Coordinator",
                  "progress": 0.25,
                  "current_step": "Orchestrating sub-harnesses",
                  "lineage": { "child_session_id": "sess-root" }
                },
                {
                  "id": "h-child",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "in_progress",
                  "title": "Backend Worker",
                  "progress": 0.6,
                  "current_step": "Patching runtime state",
                  "lineage": { "parent_task_id": "h-root", "child_session_id": "sess-child" }
                },
                {
                  "id": "h-grandchild",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "executing",
                  "title": "SQLite Migration Worker",
                  "progress": 0.85,
                  "current_step": "Running schema verification",
                  "lineage": { "parent_task_id": "h-child", "child_session_id": "sess-grandchild" }
                },
                {
                  "id": "h-wait",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "waiting",
                  "title": "Approval Gate",
                  "progress": 0.5,
                  "current_step": "Waiting for shell approval",
                  "lineage": { "parent_task_id": "h-root" }
                },
                {
                  "id": "h-int",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "interrupted",
                  "expert_name": "Fuzz Harness",
                  "progress": 0.4,
                  "current_step": "Interrupted by watchdog",
                  "lineage": { "parent_task_id": "h-root" }
                },
                {
                  "id": "h-done",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "completed",
                  "title": "Contract Verifier",
                  "progress": 1.0,
                  "current_step": "All contracts passed",
                  "lineage": { "parent_task_id": "h-child", "child_session_id": "sess-done" }
                },
                {
                  "id": "h-malformed",
                  "owner_session_id": "conv-stress",
                  "owner_turn_id": "turn-7",
                  "kind": "agent",
                  "state": "corrupted_unknown_state"
                },
                {
                  "id": "h-foreign",
                  "owner_session_id": "other-foreign-session",
                  "owner_turn_id": "turn-99",
                  "kind": "agent",
                  "state": "running",
                  "title": "Foreign Harness"
                }
              ]
            }
            """.trimIndent(),
        )

        val expectedIds = listOf("h-root", "h-child", "h-grandchild", "h-wait", "h-int", "h-done")

        for ((label, payload) in listOf("JsonObject" to objectPayload, "JsonArray" to arrayPayload)) {
            val projection = decodeAgentCoreTaskProjection(payload, "conv-stress")
            assertNotNull("$label wire shape must decode cleanly", projection)
            projection!!
            assertEquals("$label should keep all 6 valid harnesses in order", expectedIds, projection.order)
            assertEquals("$label orderedTasks size", 6, projection.orderedTasks.size)
            assertFalse("$label must filter malformed entry", "h-malformed" in projection.tasks)
            assertFalse("$label must filter foreign-session entry", "h-foreign" in projection.tasks)

            val root = projection.tasks.getValue("h-root")
            assertEquals(AgentCoreTaskState.Running, root.state)
            assertEquals("Root Coordinator", root.displayTitle)
            assertEquals(0.25, root.progress)
            assertEquals(null, root.lineage?.parentTaskId)
            assertEquals("sess-root", root.lineage?.childSessionId)

            val child = projection.tasks.getValue("h-child")
            assertEquals(AgentCoreTaskState.Running, child.state)
            assertEquals("Backend Worker", child.displayTitle)
            assertEquals(0.6, child.progress)
            assertEquals("h-root", child.lineage?.parentTaskId)

            val grandchild = projection.tasks.getValue("h-grandchild")
            assertEquals(AgentCoreTaskState.Running, grandchild.state)
            assertEquals("SQLite Migration Worker", grandchild.displayTitle)
            assertEquals(0.85, grandchild.progress)
            assertEquals("h-child", grandchild.lineage?.parentTaskId)

            val waiting = projection.tasks.getValue("h-wait")
            assertEquals(AgentCoreTaskState.Waiting, waiting.state)
            assertEquals("Approval Gate", waiting.displayTitle)
            assertEquals(0.5, waiting.progress)
            assertEquals("h-root", waiting.lineage?.parentTaskId)

            val interrupted = projection.tasks.getValue("h-int")
            assertEquals(AgentCoreTaskState.Failed, interrupted.state)
            assertEquals("Fuzz Harness", interrupted.displayTitle)
            assertEquals(0.4, interrupted.progress)
            assertEquals("h-root", interrupted.lineage?.parentTaskId)

            val completed = projection.tasks.getValue("h-done")
            assertEquals(AgentCoreTaskState.Completed, completed.state)
            assertEquals("Contract Verifier", completed.displayTitle)
            assertEquals(1.0, completed.progress)
            assertEquals("h-child", completed.lineage?.parentTaskId)
            assertTrue("$label completed harness without run_result must stay valid", completed.hasValidResultShape)
        }
    }
}

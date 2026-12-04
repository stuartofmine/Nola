// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Native iOS XCTest coverage for multi-harness runtime snapshot decoding
//   and delegated task projection node decoding/localization.

import Foundation
import XCTest
@testable import Nola

final class MultiHarnessSnapshotTests: XCTestCase {

    func testConversationRuntimeSnapshotDecodesFourConcurrentHarnesses() throws {
        let json = """
        {
          "schema_version": 1,
          "conversation_id": "conv-multi-harness-1",
          "revision": 12,
          "phase": "running",
          "active_run_id": "run-parent-9",
          "live_turn": {
            "run_id": "run-parent-9",
            "model": "claude-sonnet-4",
            "text": "Coordinating parallel harnesses...",
            "reasoning": "Splitting work into 4 isolated harnesses.",
            "started_at_ms": 1733110000000,
            "updated_at_ms": 1733110009500
          },
          "pending_interactions": [],
          "control": {
            "draft_text": "",
            "permission_profile": "cautious",
            "plan_mode": true,
            "projection_cursor": 42,
            "model_override": "claude-sonnet-4",
            "reasoning_effort": "high",
            "updated_at_ms": 1733110009000
          },
          "background_tasks": [
            {
              "id": "task_run_root",
              "title": "Refactor Rust Engine",
              "role": "coder",
              "status": "running",
              "kind": "agent",
              "summary": "Updating runtime snapshot serializer",
              "active_tool": "edit_file",
              "steps": 7,
              "parent_task_id": null,
              "child_session_id": "child-sess-1",
              "worktree_path": "/tmp/nola-wt/engine",
              "branch": "harness/engine-refactor",
              "updated_at_ms": 1733110009400
            },
            {
              "id": "task_wait_child",
              "title": "Run Security Audit",
              "role": "reviewer",
              "status": "waiting",
              "kind": "agent",
              "summary": "Waiting for shell approval",
              "active_tool": "shell",
              "steps": 3,
              "parent_task_id": "task_run_root",
              "child_session_id": "child-sess-2",
              "worktree_path": "/tmp/nola-wt/audit",
              "branch": "harness/security-audit",
              "updated_at_ms": 1733110009300
            },
            {
              "id": "task_int_child",
              "title": "Benchmark FTS5 Index",
              "role": "benchmarker",
              "status": "interrupted",
              "kind": "agent",
              "summary": "Interrupted on budget cap",
              "active_tool": "bash",
              "steps": 11,
              "parent_task_id": "task_run_root",
              "child_session_id": "child-sess-3",
              "worktree_path": "/tmp/nola-wt/bench",
              "branch": "harness/fts5-bench",
              "updated_at_ms": 1733110009200
            },
            {
              "id": "task_done_leaf",
              "title": "Verify 9-Locale Catalog",
              "role": "verifier",
              "status": "completed",
              "kind": "agent",
              "summary": "All 9 locales matched placeholders",
              "active_tool": null,
              "steps": 4,
              "parent_task_id": "task_wait_child",
              "child_session_id": "child-sess-4",
              "worktree_path": "/tmp/nola-wt/i18n",
              "branch": "harness/i18n-check",
              "updated_at_ms": 1733110009100
            }
          ],
          "last_error": null,
          "updated_at_ms": 1733110009500
        }
        """

        let snapshot = try JSONDecoder().decode(
            AppleConversationRuntimeSnapshot.self,
            from: Data(json.utf8)
        )

        XCTAssertEqual(snapshot.schemaVersion, 1)
        XCTAssertEqual(snapshot.conversationID, "conv-multi-harness-1")
        XCTAssertEqual(snapshot.revision, 12)
        XCTAssertEqual(snapshot.phase, .running)
        XCTAssertEqual(snapshot.activeRunID, "run-parent-9")
        XCTAssertEqual(snapshot.backgroundTasks.count, 4)

        let running = snapshot.backgroundTasks[0]
        XCTAssertEqual(running.id, "task_run_root")
        XCTAssertEqual(running.title, "Refactor Rust Engine")
        XCTAssertEqual(running.role, "coder")
        XCTAssertEqual(running.status, "running")
        XCTAssertEqual(running.kind, "agent")
        XCTAssertEqual(running.activeTool, "edit_file")
        XCTAssertEqual(running.steps, 7)
        XCTAssertNil(running.parentTaskId)
        XCTAssertEqual(running.childSessionId, "child-sess-1")
        XCTAssertEqual(running.worktreePath, "/tmp/nola-wt/engine")
        XCTAssertEqual(running.branch, "harness/engine-refactor")
        XCTAssertEqual(running.updatedAtMs, 1733110009400)

        let waiting = snapshot.backgroundTasks[1]
        XCTAssertEqual(waiting.id, "task_wait_child")
        XCTAssertEqual(waiting.status, "waiting")
        XCTAssertEqual(waiting.activeTool, "shell")
        XCTAssertEqual(waiting.steps, 3)
        XCTAssertEqual(waiting.parentTaskId, "task_run_root")
        XCTAssertEqual(waiting.childSessionId, "child-sess-2")
        XCTAssertEqual(waiting.worktreePath, "/tmp/nola-wt/audit")
        XCTAssertEqual(waiting.branch, "harness/security-audit")
        XCTAssertEqual(waiting.updatedAtMs, 1733110009300)

        let interrupted = snapshot.backgroundTasks[2]
        XCTAssertEqual(interrupted.id, "task_int_child")
        XCTAssertEqual(interrupted.status, "interrupted")
        XCTAssertEqual(interrupted.activeTool, "bash")
        XCTAssertEqual(interrupted.steps, 11)
        XCTAssertEqual(interrupted.parentTaskId, "task_run_root")
        XCTAssertEqual(interrupted.childSessionId, "child-sess-3")
        XCTAssertEqual(interrupted.worktreePath, "/tmp/nola-wt/bench")
        XCTAssertEqual(interrupted.branch, "harness/fts5-bench")
        XCTAssertEqual(interrupted.updatedAtMs, 1733110009200)

        let completed = snapshot.backgroundTasks[3]
        XCTAssertEqual(completed.id, "task_done_leaf")
        XCTAssertEqual(completed.status, "completed")
        XCTAssertNil(completed.activeTool)
        XCTAssertEqual(completed.steps, 4)
        XCTAssertEqual(completed.parentTaskId, "task_wait_child")
        XCTAssertEqual(completed.childSessionId, "child-sess-4")
        XCTAssertEqual(completed.worktreePath, "/tmp/nola-wt/i18n")
        XCTAssertEqual(completed.branch, "harness/i18n-check")
        XCTAssertEqual(completed.updatedAtMs, 1733110009100)
    }

    func testConversationRuntimeSnapshotDecodesWithoutBackgroundTasksField() throws {
        let legacyJSON = """
        {
          "schema_version": 1,
          "conversation_id": "conv-legacy-1",
          "revision": 3,
          "phase": "idle",
          "pending_interactions": [],
          "control": {
            "draft_text": "hello",
            "permission_profile": "cautious",
            "plan_mode": false,
            "projection_cursor": 0,
            "updated_at_ms": 1733110000000
          },
          "updated_at_ms": 1733110000000
        }
        """

        let snapshot = try JSONDecoder().decode(
            AppleConversationRuntimeSnapshot.self,
            from: Data(legacyJSON.utf8)
        )

        XCTAssertEqual(snapshot.conversationID, "conv-legacy-1")
        XCTAssertEqual(snapshot.phase, .idle)
        XCTAssertEqual(snapshot.control.draftText, "hello")
        XCTAssertTrue(snapshot.backgroundTasks.isEmpty)
    }

    func testDelegatedTaskNodeDecodesNestedLineageProgressKindAndIsActive() {
        let projection: AgentCoreJSONValue = .object([
            "order": .array([
                .string("task-root"),
                .string("task-child"),
                .string("task-done"),
                .string("task-int"),
                .string("task-stopped")
            ]),
            "tasks": .object([
                "task-root": .object([
                    "title": .string("Coordinator Harness"),
                    "state": .string("running"),
                    "expert_name": .string("Architect"),
                    "current_step": .string("Dispatching workers"),
                    "kind": .string("agent"),
                    "progress": .number(0.35),
                    "lineage": .object([
                        "child_session_id": .string("sess-root")
                    ])
                ]),
                "task-child": .object([
                    "title": .string("Nested Worker"),
                    "state": .string("waiting"),
                    "expert_name": .string("Coder"),
                    "current_step": .string("Awaiting confirmation"),
                    "kind": .string("agent"),
                    "progress": .number(0.72),
                    "lineage": .object([
                        "parent_task_id": .string("task-root"),
                        "child_session_id": .string("sess-child")
                    ])
                ]),
                "task-done": .object([
                    "title": .string("Finished Checker"),
                    "state": .string("completed"),
                    "kind": .string("agent"),
                    "progress": .signedInteger(1),
                    "lineage": .object([
                        "parent_task_id": .string("task-child"),
                        "child_session_id": .string("sess-done")
                    ])
                ]),
                "task-int": .object([
                    "expert_name": .string("Timeout Worker"),
                    "state": .string("interrupted"),
                    "kind": .string("agent"),
                    "progress": .number(0.5)
                ]),
                "task-stopped": .object([
                    "title": .string("Stopped Worker"),
                    "state": .string("stopped"),
                    "kind": .string("agent")
                ])
            ])
        ])

        let nodes = IOSDelegatedTaskNode.decodeList(from: projection)
        XCTAssertEqual(nodes.count, 5)

        XCTAssertEqual(nodes[0].id, "task-root")
        XCTAssertEqual(nodes[0].kind, "agent")
        XCTAssertEqual(nodes[0].progress, 0.35)
        XCTAssertEqual(nodes[0].lineage, IOSDelegatedTaskNode.Lineage(parentTaskID: nil, childSessionID: "sess-root"))
        XCTAssertTrue(nodes[0].isActive)

        XCTAssertEqual(nodes[1].id, "task-child")
        XCTAssertEqual(nodes[1].kind, "agent")
        XCTAssertEqual(nodes[1].progress, 0.72)
        XCTAssertEqual(nodes[1].lineage, IOSDelegatedTaskNode.Lineage(parentTaskID: "task-root", childSessionID: "sess-child"))
        XCTAssertTrue(nodes[1].isActive)

        XCTAssertEqual(nodes[2].id, "task-done")
        XCTAssertEqual(nodes[2].progress, 1.0)
        XCTAssertEqual(nodes[2].lineage, IOSDelegatedTaskNode.Lineage(parentTaskID: "task-child", childSessionID: "sess-done"))
        XCTAssertFalse(nodes[2].isActive)

        XCTAssertEqual(nodes[3].id, "task-int")
        XCTAssertEqual(nodes[3].title, "Timeout Worker")
        XCTAssertNil(nodes[3].lineage)
        XCTAssertFalse(nodes[3].isActive)

        XCTAssertEqual(nodes[4].id, "task-stopped")
        XCTAssertFalse(nodes[4].isActive)
    }

    func testHostTaskStreamPublishedListsAndOwnedHandles() throws {
        let rows = [["id": "task", "title": "Review", "kind": "subagent", "status": "completed", "child_session_id": "child"],
                    ["id": "plan", "title": "Ship", "kind": "todo", "status": "pending"]]
        var frame: [String: Any] = ["conversationId": "parent", "cursor": 7,
            "taskProjection": ["session_id": "parent", "revision": 1, "tasks": rows]]
        func decode() throws -> WebAgentTaskProjectionEvent {
            try WebAgentTaskProjectionEvent.decode(frame, conversationID: "parent", after: 7)
        }
        let summaries = try decode()
        XCTAssertEqual(summaries.items?.map(\.id), ["task", "plan"])
        XCTAssertEqual(summaries.items?.first?.child_session_id, "child")
        XCTAssertNil(summaries.projection)
        frame["taskProjection"] = ["format": "task_list_v1", "session_id": "parent", "revision": 2, "tasks": [] as [Any]] as [String: Any]
        XCTAssertEqual(try decode().items, [])
        frame["taskProjection"] = ["order": ["agent"], "revision": 3, "session_id": "core-session", "tasks": ["agent": [
            "id": "agent", "owner_session_id": "core-session", "owner_turn_id": "turn",
            "kind": "agent", "state": "running", "cancel_requested": false]]] as [String: Any]
        XCTAssertEqual(try decode().projection?.orderedTasks.first?.ownerTurnId, "turn")
        frame["conversation_id"] = "foreign"
        XCTAssertThrowsError(try decode())
        frame["conversation_id"] = "parent"
        frame["cursor"] = 6
        XCTAssertThrowsError(try decode())
        XCTAssertFalse(IOSRemoteTaskObservation.canRetry(IOSRunObservationTransportError.http(403)))
        XCTAssertFalse(IOSRemoteTaskObservation.canRetry(IOSApplicationRuntimeError.invalidResponse))
        XCTAssertTrue(IOSRemoteTaskObservation.canRetry(IOSRunObservationTransportError.http(503)))
        XCTAssertTrue(IOSRemoteTaskObservation.canRetry(URLError(.networkConnectionLost)))
    }

    func testDelegatedTaskNodeLocalizedStateLabelsForAllHarnessStates() {
        let states = ["running", "waiting", "completed", "failed", "interrupted", "stopped"]

        for state in states {
            let node = IOSDelegatedTaskNode(
                id: "node-\(state)",
                title: "Harness \(state)",
                state: state,
                expertName: nil,
                currentStep: nil,
                kind: "agent",
                progress: nil,
                lineage: nil
            )
            let label = node.localizedStateLabel.trimmingCharacters(in: .whitespacesAndNewlines)
            XCTAssertFalse(label.isEmpty, "localizedStateLabel must not be empty for state '\(state)'")
            XCTAssertFalse(label.hasPrefix("chat.task.state."), "localizedStateLabel returned raw key '\(label)' for state '\(state)'")

            if state == "interrupted" || state == "stopped" {
                XCTAssertNotEqual(
                    label.lowercased(),
                    state,
                    "localizedStateLabel must map '\(state)' to a localized label, not raw '\(state)'"
                )
            }
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
import Foundation
import XCTest
@testable import Nola

final class MacConversationRuntimeSnapshotTests: XCTestCase {
    func testDecodesRustRuntimeSnapshotAndPreservesFifoInteractions() throws {
        let json = """
        {
          "schema_version": 1,
          "conversation_id": "conv-apple-1",
          "revision": 11,
          "phase": "waiting_interaction",
          "active_run_id": "run-99",
          "live_turn": {
            "run_id": "run-99",
            "model": "gpt-5",
            "text": "Partial stream",
            "reasoning": "Checking plan",
            "started_at_ms": 1700000000000,
            "updated_at_ms": 1700000001000
          },
          "pending_interactions": [
            {
              "kind": "approval",
              "request_id": "zzz-first",
              "conversation_id": "conv-apple-1",
              "tool_name": "bash",
              "reason": "Run tests"
            },
            {
              "kind": "user_question",
              "request_id": "q-1",
              "conversation_id": "conv-apple-1",
              "question": "Pick target",
              "options": ["macOS", "iOS"]
            },
            {
              "kind": "approval",
              "request_id": "aaa-second",
              "conversation_id": "conv-apple-1",
              "tool_name": "write_file",
              "reason": "Write file"
            }
          ],
          "control": {
            "draft_text": "Saved draft",
            "permission_profile": "allow_all",
            "plan_mode": true,
            "projection_cursor": 24,
            "model_override": "gpt-5",
            "reasoning_effort": "high",
            "updated_at_ms": 1700000001000
          },
          "updated_at_ms": 1700000001000
        }
        """
        let snap = try JSONDecoder().decode(
            AppleConversationRuntimeSnapshot.self,
            from: Data(json.utf8)
        )
        XCTAssertEqual(snap.schemaVersion, 1)
        XCTAssertEqual(snap.conversationID, "conv-apple-1")
        XCTAssertEqual(snap.revision, 11)
        XCTAssertEqual(snap.phase, .waitingInteraction)
        XCTAssertEqual(snap.liveTurn?.text, "Partial stream")
        XCTAssertEqual(snap.control.draftText, "Saved draft")
        XCTAssertEqual(snap.control.permissionProfile, "allow_all")
        XCTAssertTrue(snap.control.planMode)
        XCTAssertEqual(snap.control.projectionCursor, 24)
        XCTAssertEqual(snap.pendingApprovals.map(\.requestID), ["zzz-first", "aaa-second"])
        XCTAssertEqual(snap.pendingQuestions.map(\.requestID), ["q-1"])
    }

    @MainActor
    func testJournalBackedAssistantMessageSuppressesDuplicateDockedV2UISurface() {
        let parisSurfaceJSON = """
        {
          "identity": {
            "surface_id": "paris_trip",
            "owner": {
              "conversation_id": "conv-paris",
              "message_id": "msg-assistant-1",
              "originating_run_id": "run-1"
            }
          },
          "revision": 1
        }
        """
        let mountedSurfaceJSON = """
        {
          "surface_id": "mounted_inline_card",
          "revision": 1
        }
        """
        let orphanSurfaceJSON = """
        {
          "identity": {
            "surface_id": "orphan_card",
            "owner": {
              "conversation_id": "conv-paris",
              "message_id": "msg-not-in-transcript"
            }
          },
          "revision": 1
        }
        """

        // Journal-backed assistant message has empty uiSurfaceParts because
        // MacJournalMessageTextView loads its parts lazily from the journal store.
        let assistantMessage = MacChatMessage(
            role: .assistant,
            text: "我来帮你规划巴黎之旅！",
            createdAt: Date(),
            canonicalMessageID: "msg-assistant-1",
            uiSurfaceParts: [],
            uiHistoryReferences: []
        )

        let filtered = MacConversationCanvas.filterUnrenderedV2UISurfaces(
            v2Surfaces: [parisSurfaceJSON, mountedSurfaceJSON, orphanSurfaceJSON],
            messages: [assistantMessage],
            mountedInlineSurfaceIDs: ["mounted_inline_card"]
        )

        XCTAssertEqual(filtered.map(\.key), ["orphan_card"])
    }
}

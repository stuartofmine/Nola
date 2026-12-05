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

    func testControlPatchTriStateNullClearingEncoding() throws {
        let clearPatch = AppleConversationControlPatch(
            planMode: true,
            clearModelOverride: true,
            clearReasoningEffort: true
        )
        let clearData = try JSONEncoder().encode(clearPatch)
        let clearObj = try XCTUnwrap(JSONSerialization.jsonObject(with: clearData) as? [String: Any])
        XCTAssertEqual(clearObj["plan_mode"] as? Bool, true)
        XCTAssertTrue(clearObj["model_override"] is NSNull)
        XCTAssertTrue(clearObj["reasoning_effort"] is NSNull)
        XCTAssertNil(clearObj["draft_text"])

        let omitPatch = AppleConversationControlPatch(planMode: false)
        let omitData = try JSONEncoder().encode(omitPatch)
        let omitObj = try XCTUnwrap(JSONSerialization.jsonObject(with: omitData) as? [String: Any])
        XCTAssertEqual(omitObj["plan_mode"] as? Bool, false)
        XCTAssertFalse(omitObj.keys.contains("model_override"))
        XCTAssertFalse(omitObj.keys.contains("reasoning_effort"))

        let setPatch = AppleConversationControlPatch(
            modelOverride: "gpt-5",
            reasoningEffort: "high"
        )
        let setData = try JSONEncoder().encode(setPatch)
        let setObj = try XCTUnwrap(JSONSerialization.jsonObject(with: setData) as? [String: Any])
        XCTAssertEqual(setObj["model_override"] as? String, "gpt-5")
        XCTAssertEqual(setObj["reasoning_effort"] as? String, "high")
    }

    func testMultiHostRosterAddSwitchRenameRemoveAndMetadata() throws {
        let suiteName = "nola.test.mac.host-roster.\(UUID().uuidString)"
        guard let defaults = UserDefaults(suiteName: suiteName) else {
            XCTFail("Expected isolated UserDefaults suite")
            return
        }
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let store = MacRemoteHostConfigurationStore(
            userDefaults: defaults,
            usesEphemeralCredentials: true
        )

        XCTAssertTrue(store.listSavedHosts().isEmpty)
        XCTAssertNil(store.activeHostID())
        XCTAssertNil(store.load())

        let hostA = try store.upsertHost(
            MacRemoteHostConfiguration(
                baseURL: try XCTUnwrap(URL(string: "https://studio.local:5001")),
                token: "tok-alpha",
                expectedHostID: "host-alpha"
            ),
            displayName: "Studio Mac",
            makeActive: true
        )
        XCTAssertEqual(store.listSavedHosts().count, 1)
        XCTAssertEqual(store.activeHostID(), hostA.id)
        XCTAssertEqual(store.load()?.token, "tok-alpha")
        XCTAssertEqual(store.load()?.baseURL.absoluteString, "https://studio.local:5001")

        let hostB = try store.upsertHost(
            MacRemoteHostConfiguration(
                baseURL: try XCTUnwrap(URL(string: "https://mini.local:5001")),
                token: "tok-beta",
                expectedHostID: "host-beta"
            ),
            displayName: "Mac Mini",
            makeActive: true
        )
        XCTAssertEqual(store.listSavedHosts().count, 2)
        XCTAssertEqual(store.activeHostID(), hostB.id)
        XCTAssertEqual(store.load()?.token, "tok-beta")

        XCTAssertTrue(store.selectActiveHost(id: hostA.id))
        XCTAssertEqual(store.activeHostID(), hostA.id)
        XCTAssertEqual(store.load()?.token, "tok-alpha")
        XCTAssertEqual(store.load()?.expectedHostID, "host-alpha")

        XCTAssertTrue(store.renameHost(id: hostA.id, name: "Primary Studio"))
        XCTAssertEqual(
            store.listSavedHosts().first(where: { $0.id == hostA.id })?.displayName,
            "Primary Studio"
        )

        store.updateHostMetadata(id: hostA.id, workspaceRoot: "/Users/dev/work", modelCount: 4)
        let updatedA = try XCTUnwrap(store.listSavedHosts().first(where: { $0.id == hostA.id }))
        XCTAssertEqual(updatedA.lastWorkspaceRoot, "/Users/dev/work")
        XCTAssertEqual(updatedA.lastModelCount, 4)

        XCTAssertTrue(store.removeHost(id: hostA.id))
        XCTAssertEqual(store.listSavedHosts().count, 1)
        XCTAssertEqual(store.activeHostID(), hostB.id)
        XCTAssertEqual(store.load()?.token, "tok-beta")

        XCTAssertTrue(store.removeHost(id: hostB.id))
        XCTAssertTrue(store.listSavedHosts().isEmpty)
        XCTAssertNil(store.activeHostID())
        XCTAssertNil(store.load())
    }

    func testLegacySingleHostMigratesIntoMultiHostRosterOnFirstLoad() throws {
        let suiteName = "nola.test.mac.host-migration.\(UUID().uuidString)"
        guard let defaults = UserDefaults(suiteName: suiteName) else {
            XCTFail("Expected isolated UserDefaults suite")
            return
        }
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let store = MacRemoteHostConfigurationStore(
            userDefaults: defaults,
            usesEphemeralCredentials: true,
            legacySingleHostProvider: {
                ("https://legacy-host.local:5001", "legacy-token-123", "legacy-host-id")
            }
        )

        let loaded = try XCTUnwrap(store.load())
        XCTAssertEqual(loaded.baseURL.absoluteString, "https://legacy-host.local:5001")
        XCTAssertEqual(loaded.token, "legacy-token-123")
        XCTAssertEqual(loaded.expectedHostID, "legacy-host-id")

        let hosts = store.listSavedHosts()
        XCTAssertEqual(hosts.count, 1)
        XCTAssertEqual(hosts[0].displayName, "legacy-host.local")
        XCTAssertEqual(hosts[0].hostID, "legacy-host-id")
        XCTAssertEqual(store.activeHostID(), hosts[0].id)

        // Calling again must not duplicate the migrated host.
        XCTAssertEqual(store.listSavedHosts().count, 1)
    }

    func testDecodesRemoteWorkspaceDirectoryListing() throws {
        let json = """
        {
          "path": "/Users/dev/Projects",
          "parent": null,
          "entries": [
            { "name": "Nola", "path": "/Users/dev/Projects/Nola", "is_root": false }
          ],
          "shared_root_dirs": ["/Users/dev/Projects"],
          "default_workspace_dir": "/Users/dev/.nola/scratch",
          "is_scratch_workspace": true,
          "recent_workspaces": ["/Users/dev/Projects/Nola"]
        }
        """
        let listing = try JSONDecoder().decode(
            MacRemoteWorkspaceDirectoryListing.self,
            from: Data(json.utf8)
        )
        XCTAssertEqual(listing.path, "/Users/dev/Projects")
        XCTAssertNil(listing.parent)
        XCTAssertEqual(listing.entries.count, 1)
        XCTAssertEqual(listing.entries[0].name, "Nola")
        XCTAssertEqual(listing.entries[0].path, "/Users/dev/Projects/Nola")
        XCTAssertFalse(listing.entries[0].isRoot)
        XCTAssertEqual(listing.sharedRootDirs, ["/Users/dev/Projects"])
        XCTAssertEqual(listing.defaultWorkspaceDir, "/Users/dev/.nola/scratch")
        XCTAssertTrue(listing.isScratchWorkspace)
        XCTAssertEqual(listing.recentWorkspaces, ["/Users/dev/Projects/Nola"])
    }

    func testControlPatchEncodesPermissionProfileAndPlanModeForIdleRemoteSync() throws {
        let patch = AppleConversationControlPatch(permissionProfile: "allow_all", planMode: true)
        let encoded = try JSONEncoder().encode(patch)
        let obj = try XCTUnwrap(try JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        XCTAssertEqual(obj["permission_profile"] as? String, "allow_all")
        XCTAssertEqual(obj["plan_mode"] as? Bool, true)
        XCTAssertNil(obj["model_override"])
        XCTAssertNil(obj["reasoning_effort"])
    }
}

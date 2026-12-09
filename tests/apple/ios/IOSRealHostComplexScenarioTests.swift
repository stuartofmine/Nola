// SPDX-License-Identifier: Apache-2.0
// Real-scenario, zero-mock iOS Simulator E2E tests against a LIVE `nola web` Host + REAL complex
// binary fixtures (real macOS-generated `image/heic` photo, strict vision API rejecting HEIC,
// real cautious-mode tool approval emitting `permission_resolved`, real `runtime-state` sync,
// real AES-GCM encrypted mobile transport, and local `IOSCoreAgentTurnRunner` real media delivery).

import Foundation
import UniformTypeIdentifiers
import XCTest
@testable import Nola

final class IOSRealHostComplexScenarioTests: XCTestCase {
    private struct BootstrapEnv: Decodable {
        let host_url: String
        let token: String
        let fixture_dir: String
        let workspace_dir: String
        let model_url: String
        let model_id: String
    }

    private func loadBootstrapEnv() -> BootstrapEnv? {
        let env = ProcessInfo.processInfo.environment
        if let host = env["NOLA_REAL_E2E_HOST_URL"], !host.isEmpty,
           let token = env["NOLA_REAL_E2E_TOKEN"], !token.isEmpty,
           let fixtures = env["NOLA_REAL_E2E_FIXTURE_DIR"], !fixtures.isEmpty {
            return BootstrapEnv(
                host_url: host,
                token: token,
                fixture_dir: fixtures,
                workspace_dir: env["NOLA_REAL_E2E_WORKSPACE_DIR"] ?? "",
                model_url: env["NOLA_REAL_E2E_MODEL_URL"] ?? "",
                model_id: env["NOLA_REAL_E2E_MODEL_ID"] ?? "e2e-vision-pro"
            )
        }
        let bootstrapURL = URL(fileURLWithPath: "/tmp/nola_ios_real_e2e_env.json")
        guard let data = try? Data(contentsOf: bootstrapURL),
              let decoded = try? JSONDecoder().decode(BootstrapEnv.self, from: data) else {
            return nil
        }
        return decoded
    }

    private func buildEncryptedMobileRequest(
        baseURL: URL,
        path: String,
        method: String = "POST",
        body: [String: Any]? = nil,
        token: String,
        acceptSSE: Bool = false
    ) throws -> URLRequest {
        var req = URLRequest(url: WebAgentProvider.mobileURL(baseURL: baseURL, path: path))
        req.httpMethod = method
        req.setValue("ios", forHTTPHeaderField: "X-Nola-Client")
        if acceptSSE {
            req.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        }
        if let body {
            let encrypted = try WebAgentProvider.encryptMobileJSON(body, token: token)
            req.httpBody = try JSONSerialization.data(withJSONObject: encrypted)
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        }
        WebAgentProvider.applyMobileAuth(to: &req, token: token)
        return req
    }

    private func decryptSSEObjectIfNeeded(_ raw: [String: Any], token: String) -> [String: Any] {
        if raw["ciphertext"] != nil,
           let decrypted = try? WebAgentProvider.decryptMobileJSON(raw, token: token) {
            return decrypted
        }
        return raw
    }

    func testRealHEICTranscodingStrictVisionLiveHostApprovalAndControlState() async throws {
        guard let cfg = loadBootstrapEnv(), let baseURL = URL(string: cfg.host_url) else {
            throw XCTSkip("Run via scripts/run_mobile_real_scenario_e2e.py --platform ios to attach live nola web Host")
        }

        // 1. Load REAL macOS-generated HEIC photo and verify ChatAttachmentPipeline transcodes it to JPEG!
        let heicURL = URL(fileURLWithPath: cfg.fixture_dir).appendingPathComponent("iphone_photo.heic")
        let heicData = try Data(contentsOf: heicURL)
        XCTAssertGreaterThan(heicData.count, 256, "Real HEIC photo must be non-empty")
        XCTAssertLessThan(heicData.count, 4 * 1024 * 1024, "Test specifically exercises <= 4MB HEIC transcoding")

        let normalized = try ChatAttachmentPipeline.normalizedImagePayload(data: heicData, contentType: .heic)
        XCTAssertEqual(normalized.mimeType, "image/jpeg", "iPhone HEIC photo must be transcoded to image/jpeg even when <= 4MB")
        XCTAssertTrue(
            normalized.data.starts(with: [0xFF, 0xD8, 0xFF]),
            "Transcoded output must have valid JPEG magic bytes"
        )

        // 2. Connect real WebAgentProvider to LIVE `nola web` Host (zero mocks, real AES-GCM + mobile token!)
        let providerConfig = WebAgentProvider.Config(baseURL: baseURL, token: cfg.token, model: cfg.model_id)
        let provider = WebAgentProvider(config: providerConfig)

        let createReq = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations",
            method: "POST",
            body: ["title": "iOS Real Scenario E2E"],
            token: cfg.token
        )
        let (createData, createResp) = try await URLSession.shared.data(for: createReq)
        XCTAssertEqual((createResp as? HTTPURLResponse)?.statusCode, 200)
        let rawCreated = try XCTUnwrap(JSONSerialization.jsonObject(with: createData) as? [String: Any])
        let createdObj = decryptSSEObjectIfNeeded(rawCreated, token: cfg.token)
        let remoteConvID = try XCTUnwrap((createdObj["conversationId"] as? String) ?? (createdObj["id"] as? String))
        XCTAssertFalse(remoteConvID.isEmpty)

        // 3. Patch control state (`cautious`, `reasoning_effort = high`, `model_override`) & verify snapshot
        let patched = try await provider.patchConversationControlState(
            conversationID: remoteConvID,
            patch: AppleConversationControlPatch(
                permissionProfile: "cautious",
                planMode: false,
                modelOverride: cfg.model_id,
                reasoningEffort: "high"
            )
        )
        XCTAssertEqual(patched.control.permissionProfile, "cautious")
        XCTAssertEqual(patched.control.reasoningEffort, "high")

        let snapshot = try await provider.fetchConversationRuntimeSnapshot(conversationID: remoteConvID)
        XCTAssertEqual(snapshot.control.permissionProfile, "cautious")
        XCTAssertEqual(snapshot.control.reasoningEffort, "high")

        // 4. Turn 1: Send transcoded real HEIC->JPEG attachment over AES-GCM to live Host -> strict vision model server
        // (If HEIC had not been transcoded, the strict model server rejects with HTTP 400!)
        let jpegB64 = normalized.data.base64EncodedString()
        let turn1Req = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations/\(remoteConvID)/messages",
            method: "POST",
            body: [
                "content": "[E2E_VISION] 请检查我上传的 iPhone 照片",
                "expert_dispatch": "main_agent",
                "attachments": [[
                    "name": "iphone_photo.jpg",
                    "mime_type": normalized.mimeType,
                    "data_base64": jpegB64,
                    "kind": "image"
                ]]
            ],
            token: cfg.token,
            acceptSSE: true
        )
        let (turn1Bytes, turn1Resp) = try await URLSession.shared.bytes(for: turn1Req)
        XCTAssertEqual((turn1Resp as? HTTPURLResponse)?.statusCode, 200)
        var turn1Text = ""
        var turn1Errors: [String] = []
        var sawTurn1Completed = false
        for try await line in turn1Bytes.lines {
            guard line.hasPrefix("data: ") else { continue }
            let payload = String(line.dropFirst(6)).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !payload.isEmpty, payload != "[DONE]",
                  let data = payload.data(using: .utf8),
                  let rawObj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { continue }
            let obj = decryptSSEObjectIfNeeded(rawObj, token: cfg.token)
            if let ev = WebAgentProvider.parseSSEObject(obj) {
                switch ev {
                case .v2TextDelta(let delta): turn1Text += delta
                case .v2TurnCompleted: sawTurn1Completed = true
                case .error(let msg): turn1Errors.append(msg)
                default: break
                }
            }
        }
        XCTAssertTrue(turn1Errors.isEmpty, "Real Turn 1 SSE must have zero protocol violation errors, got: \(turn1Errors)")
        XCTAssertTrue(sawTurn1Completed, "Real Turn 1 must emit v2TurnCompleted")
        XCTAssertTrue(turn1Text.contains("VISION_JPEG_VERIFIED:1"), "Strict vision server must verify real JPEG bytes, got: \(turn1Text)")

        // 5. Turn 2: Real cautious-mode bash tool approval -> live Host emits `permission_requested` ->
        // iOS calls `provider.v2RespondPermission` -> live Host emits `permission_resolved` + tool result!
        let turn2Req = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations/\(remoteConvID)/messages",
            method: "POST",
            body: [
                "content": "[E2E_TOOL_APPROVAL] 请覆盖 e2e_target.txt",
                "expert_dispatch": "main_agent",
                "permissionProfile": "cautious"
            ],
            token: cfg.token,
            acceptSSE: true
        )
        let (turn2Bytes, turn2Resp) = try await URLSession.shared.bytes(for: turn2Req)
        XCTAssertEqual((turn2Resp as? HTTPURLResponse)?.statusCode, 200)
        var turn2Text = ""
        var turn2Errors: [String] = []
        var approvedRequest = false
        var sawTurn2Completed = false
        for try await line in turn2Bytes.lines {
            guard line.hasPrefix("data: ") else { continue }
            let payload = String(line.dropFirst(6)).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !payload.isEmpty, payload != "[DONE]",
                  let data = payload.data(using: .utf8),
                  let rawObj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { continue }
            let obj = decryptSSEObjectIfNeeded(rawObj, token: cfg.token)
            if let ev = WebAgentProvider.parseSSEObject(obj) {
                switch ev {
                case .v2PermissionRequested(let requestID, _, _, _, _, _, _):
                    approvedRequest = true
                    try await provider.v2RespondPermission(
                        conversationID: remoteConvID,
                        requestID: requestID,
                        allow: true,
                        scope: "once"
                    )
                case .permissionRequest(let req, _):
                    approvedRequest = true
                    try await provider.v2RespondPermission(
                        conversationID: remoteConvID,
                        requestID: req.id,
                        allow: true,
                        scope: "once"
                    )
                case .v2TextDelta(let delta): turn2Text += delta
                case .v2TurnCompleted: sawTurn2Completed = true
                case .error(let msg): turn2Errors.append(msg)
                default: break
                }
            }
        }
        XCTAssertTrue(approvedRequest, "Turn 2 under cautious mode must trigger real permission_requested")
        XCTAssertTrue(turn2Errors.isEmpty, "Real approval flow (including permission_resolved) must produce ZERO errors, got: \(turn2Errors)")
        XCTAssertTrue(sawTurn2Completed, "Turn 2 must complete cleanly after approval")
        XCTAssertTrue(turn2Text.contains("TOOL_APPROVAL_FLOW_VERIFIED"), "Turn 2 must complete tool execution, got: \(turn2Text)")

        // 6. Verify real `IOSCoreAgentTurnRunner.buildMediaPayloads` preserves the transcoded JPEG
        let coreMedia = IOSCoreAgentTurnRunner.buildMediaPayloads(
            attachments: [ModelInput.Attachment(name: "iphone_photo.jpg", mimeType: normalized.mimeType, base64Data: jpegB64)],
            userContentJSON: nil
        )
        XCTAssertEqual(coreMedia.count, 1)
        XCTAssertEqual(coreMedia.first?["mime_type"] as? String, "image/jpeg")
        XCTAssertEqual(coreMedia.first?["bytes_base64"] as? String, jpegB64)

        // 7. Turn 3: Real mid-stream cancellation preserves partial text and unblocks Host cleanly
        let turn3Req = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations/\(remoteConvID)/messages",
            method: "POST",
            body: [
                "content": "[E2E_SLOW_STREAM] iOS 慢速流式取消测试",
                "expert_dispatch": "main_agent"
            ],
            token: cfg.token,
            acceptSSE: true
        )
        let (turn3Bytes, turn3Resp) = try await URLSession.shared.bytes(for: turn3Req)
        XCTAssertEqual((turn3Resp as? HTTPURLResponse)?.statusCode, 200)
        var partialText = ""
        var cancelSent = false
        for try await line in turn3Bytes.lines {
            guard line.hasPrefix("data: ") else { continue }
            let payload = String(line.dropFirst(6)).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !payload.isEmpty, payload != "[DONE]",
                  let data = payload.data(using: .utf8),
                  let rawObj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { continue }
            let obj = decryptSSEObjectIfNeeded(rawObj, token: cfg.token)
            if case .v2TextDelta(let delta) = WebAgentProvider.parseSSEObject(obj) {
                partialText += delta
                if partialText.contains("SLOW_TEXT_PARTIAL_START") && !cancelSent {
                    cancelSent = true
                    let cancelReq = try buildEncryptedMobileRequest(
                        baseURL: baseURL,
                        path: "chat/conversations/\(remoteConvID)/cancel",
                        method: "POST",
                        body: [:],
                        token: cfg.token
                    )
                    let (_, cancelResp) = try await URLSession.shared.data(for: cancelReq)
                    XCTAssertTrue((200..<300).contains((cancelResp as? HTTPURLResponse)?.statusCode ?? 0))
                }
            }
        }
        XCTAssertTrue(partialText.contains("SLOW_TEXT_PARTIAL_START"), "Slow stream must receive partial text before cancel")
        XCTAssertTrue(cancelSent, "Cancel request must have been sent to live Host")

        // Clean up remote conversation on live Host
        let delReq = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations/\(remoteConvID)",
            method: "DELETE",
            body: nil,
            token: cfg.token
        )
        let (_, delResp) = try await URLSession.shared.data(for: delReq)
        XCTAssertTrue((200..<300).contains((delResp as? HTTPURLResponse)?.statusCode ?? 0))
    }

    func testAllPagesMemoryDataSourcesSecurityPolicyCapabilitiesAndActivityEndToEnd() async throws {
        guard let cfg = loadBootstrapEnv(), let baseURL = URL(string: cfg.host_url) else {
            throw XCTSkip("Run via scripts/run_mobile_real_scenario_e2e.py --platform ios to attach live nola web Host")
        }

        // Helper to execute encrypted mobile JSON requests and decrypt response object
        func mobileJSON(
            path: String,
            method: String = "GET",
            body: [String: Any]? = nil
        ) async throws -> (Int, [String: Any]) {
            let req = try buildEncryptedMobileRequest(
                baseURL: baseURL,
                path: path,
                method: method,
                body: body,
                token: cfg.token
            )
            let (data, resp) = try await URLSession.shared.data(for: req)
            let status = (resp as? HTTPURLResponse)?.statusCode ?? 0
            let raw = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
            return (status, decryptSSEObjectIfNeeded(raw, token: cfg.token))
        }

        // 1. Information / Memory & Data Sources on live Host (real create -> list -> delete)
        let memSentinel = "iOS-Real-E2E-Memory-\(UUID().uuidString.prefix(8))"
        let (createMemStatus, createdMem) = try await mobileJSON(
            path: "memory",
            method: "POST",
            body: [
                "title": "iOS E2E Memory",
                "content": memSentinel,
                "scope": "global",
                "kind": "preference"
            ]
        )
        XCTAssertEqual(createMemStatus, 200, "POST /api/memory must succeed")
        let memID = (createdMem["item"] as? [String: Any])?["id"] as? String
            ?? (createdMem["record"] as? [String: Any])?["id"] as? String
            ?? ""
        XCTAssertFalse(memID.isEmpty, "Created memory must return an id: \(createdMem)")

        let (listMemStatus, listedMem) = try await mobileJSON(path: "memory")
        XCTAssertEqual(listMemStatus, 200, "GET /api/memory must succeed")
        let memItems = (listedMem["items"] as? [[String: Any]]) ?? []
        XCTAssertTrue(
            memItems.contains { ($0["content"] as? String)?.contains(memSentinel) == true },
            "GET /api/memory must contain newly created memory"
        )

        let (delMemStatus, _) = try await mobileJSON(path: "memory/\(memID)", method: "DELETE")
        XCTAssertTrue((200..<300).contains(delMemStatus), "DELETE /api/memory/{id} must succeed")

        let (dsStatus, dsObj) = try await mobileJSON(path: "data-sources")
        XCTAssertEqual(dsStatus, 200, "GET /api/data-sources must succeed")
        XCTAssertNotNil(dsObj["data_sources"] ?? dsObj["items"], "GET /api/data-sources must return data_sources/items")

        // 2. Local SQLite v2 IOSApplicationRuntime parity (listMemories + security_policy_get / patch / revoke_rule)
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-ios-e2e-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let localRuntime = try IOSApplicationRuntime(databaseURL: tempDir.appendingPathComponent("nola-e2e.db"))
        let initialMemories = try localRuntime.listMemories(limit: 100)
        XCTAssertNotNil(initialMemories)

        func runLocalAgentCommand(_ payload: [String: Any]) throws -> Data {
            let rawData = try JSONSerialization.data(withJSONObject: payload)
            let cmd = try JSONDecoder().decode(AgentCoreJSONValue.self, from: rawData)
            let res = try localRuntime.executeAgentCommand(cmd)
            return try JSONEncoder().encode(res)
        }

        let getPolicyData = try runLocalAgentCommand(["type": "security_policy_get"])
        let initialPolicy = try XCTUnwrap(IOSSecurityPolicyState.decode(from: getPolicyData))
        let targetMode = initialPolicy.piiRedactionMode == .always ? "auto" : "always"

        let patchPolicyData = try runLocalAgentCommand([
            "type": "security_policy_patch",
            "pii_redaction_mode": targetMode,
            "data_boundary": ["auto_recall_memory_default": false]
        ])
        let patchedPolicy = try XCTUnwrap(IOSSecurityPolicyState.decode(from: patchPolicyData))
        XCTAssertEqual(patchedPolicy.piiRedactionMode.rawValue, targetMode)

        let revokeData = try runLocalAgentCommand(["type": "security_policy_revoke_rule"])
        XCTAssertNotNil(IOSSecurityPolicyState.decode(from: revokeData))

        // 3. Settings & Permissions & Data on live Host (GET / PATCH /api/security/policy roundtrip)
        let (secGetStatus, secGetObj) = try await mobileJSON(path: "security/policy")
        XCTAssertEqual(secGetStatus, 200, "GET /api/security/policy must succeed")
        XCTAssertNotNil(secGetObj["data_boundary"] ?? secGetObj["tool_policy"])

        let (secPatchStatus, secPatchedObj) = try await mobileJSON(
            path: "security/policy",
            method: "PATCH",
            body: ["data_boundary": ["pii_redaction_mode": "always"]]
        )
        XCTAssertEqual(secPatchStatus, 200, "PATCH /api/security/policy must succeed")
        let hostDataBoundary = secPatchedObj["data_boundary"] as? [String: Any]
        XCTAssertEqual(hostDataBoundary?["pii_redaction_mode"] as? String, "always")

        // Restore default pii_redaction_mode
        let (secRestoreStatus, _) = try await mobileJSON(
            path: "security/policy",
            method: "PATCH",
            body: ["data_boundary": ["pii_redaction_mode": "auto"]]
        )
        XCTAssertEqual(secRestoreStatus, 200)

        // 4. Activity & Capabilities on live Host (/api/goals, /api/automations, /api/skills, /api/agent-rooms, /api/execution-backends/usage)
        for endpoint in [
            "goals",
            "automations",
            "skills",
            "agent-rooms",
            "execution-backends/usage"
        ] {
            let (status, payload) = try await mobileJSON(path: endpoint)
            XCTAssertEqual(status, 200, "GET /api/\(endpoint) must return 200 on live Host, got \(status): \(payload)")
        }
    }
}

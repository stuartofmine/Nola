// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Real, zero-mock-HTTP, 7-turn end-to-end test between the iOS Swift client
//   (WebAgentProvider + IOSApplicationRuntime + LocalConversationStore + IOSAssistantJournalConsumer)
//   and a live compiled Rust `nola server` over real loopback URLSession HTTP/SSE.
// - Activation: Reads `/tmp/nola_live_ios_e2e_config.json`. When absent, skips cleanly via XCTSkip
//   so normal offline test runs stay green.

import Foundation
import XCTest
@testable import Nola

final class RealHostComplexMultiTurnE2ETests: XCTestCase {
    private static let configPath = "/tmp/nola_live_ios_e2e_config.json"
    private static let liveLogPath = "/tmp/nola_live_ios_e2e.log"

    private func log(_ msg: String) {
        let line = "[\(String(format: "%.2f", Date().timeIntervalSince1970))] \(msg)\n"
        print(msg)
        if let data = line.data(using: .utf8) {
            if FileManager.default.fileExists(atPath: Self.liveLogPath),
               let handle = try? FileHandle(forWritingTo: URL(fileURLWithPath: Self.liveLogPath)) {
                _ = try? handle.seekToEnd()
                try? handle.write(contentsOf: data)
                try? handle.close()
            } else {
                try? data.write(to: URL(fileURLWithPath: Self.liveLogPath))
            }
        }
    }

    private struct LiveHostConfig: Decodable {
        let base_url: String
        let host_id: String
        let access_token: String
        let model: String
    }

    private struct TurnOutcome {
        let identity: IOSCanonicalAgentTurnIdentity
        let boundIdentity: IOSRemoteSubmissionIdentity
        let requestDigest: String
        let expectedParentMessageID: String?
        let sourceAdmitted: Bool
        let streamedText: String
        let streamedReasoning: String
        let toolStarts: [String]
        let toolFinishes: [(name: String, isError: Bool, summary: String)]
        let permissionRequests: [(requestID: String, tool: String)]
        let errors: [String]
        let terminalStatus: String?
        let completedEventSeen: Bool
    }

    private func loadLiveConfigOrSkip() throws -> LiveHostConfig {
        let url = URL(fileURLWithPath: Self.configPath)
        guard FileManager.default.fileExists(atPath: url.path) else {
            throw XCTSkip("Live Rust Host E2E config not present at \(Self.configPath)")
        }
        let data = try Data(contentsOf: url)
        return try JSONDecoder().decode(LiveHostConfig.self, from: data)
    }

    private func makeModelInput(
        prompt: String,
        conversationID: String,
        identity: IOSCanonicalAgentTurnIdentity,
        expectedParentMessageID: String?,
        permissionProfile: String = "cautious"
    ) -> ModelInput {
        var prefs: [String: String] = [
            "message": prompt,
            "host_conversation_id": conversationID,
            "submission_id": identity.submissionID,
            "user_message_id": identity.userMessageID,
            "assistant_message_id": identity.assistantMessageID,
            "permission_profile": permissionProfile,
            "host_allow_local_dev_tools": "true",
        ]
        if let parent = expectedParentMessageID, !parent.isEmpty {
            prefs["expected_parent_message_id"] = parent
        }
        return ModelInput(
            dateRange: .init(start: "2026-12-03", end: "2026-12-03"),
            candidates: [],
            userPrefs: prefs
        )
    }

    /// Executes one full remote turn using the EXACT iOS ChatManager remote pipeline:
    /// prepareRemoteSubmission -> confirmedTerminalOwner -> prepareHostToolPlan (frontier + model + tool-plan) ->
    /// bindRemoteSubmissionRequest -> generateAgentEventStream (real URLSession SSE) ->
    /// submissionReceipt + permission approval + journalConsumer hints + terminal seal.
    @MainActor
    private func runRealRemoteTurn(
        label: String,
        prompt: String,
        provider: WebAgentProvider,
        runtime: IOSApplicationRuntime,
        convStore: LocalConversationStore,
        conversationID: String,
        sourceWitness: IOSConfirmedTerminalOwner?,
        expectedParentOverride: String? = nil,
        permissionProfile: String = "cautious",
        autoApprovePermission: Bool = true,
        cancelAfterPartialText: String? = nil
    ) async throws -> TurnOutcome {
        let hostID = try XCTUnwrap(provider.journalSourceHostID, "\(label): provider must have journalSourceHostID")
        let clientID = provider.observationClientID
        let turnIdentity = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())

        log("[E2E \(label)] Preparing remote submission: submission_id=\(turnIdentity.submissionID) assistant_id=\(turnIdentity.assistantMessageID) sourceWitness=\(sourceWitness?.assistant_message_id ?? "nil")")

        try convStore.prepareRemoteSubmission(.init(
            sourceHostID: hostID,
            clientID: clientID,
            conversationID: conversationID,
            conversationTitle: "Real 7-Turn E2E",
            identity: turnIdentity,
            userText: prompt,
            userContentJSON: nil,
            contextCheckpointID: nil,
            createdAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
        ))

        let intent = try XCTUnwrap(
            try convStore.remoteSubmissionIntent(conversationID: conversationID),
            "\(label): remoteSubmissionIntent must exist after prepareRemoteSubmission"
        )

        let parentHint = expectedParentOverride ?? sourceWitness?.assistant_message_id
        let input = makeModelInput(
            prompt: prompt,
            conversationID: conversationID,
            identity: turnIdentity,
            expectedParentMessageID: parentHint,
            permissionProfile: permissionProfile
        )

        let rawPayload = provider.makeHostAgentPayload(input: input)
        let semanticRequest: [String: Any]
        do {
            semanticRequest = try await provider.prepareHostToolPlan(
                rawPayload,
                sourceRunID: sourceWitness?.run_id,
                sourceAssistantMessageID: sourceWitness?.assistant_message_id
            )
        } catch {
            _ = try? convStore.abandonPreparedSubmission(intent.identity)
            log("[E2E \(label)] prepareHostToolPlan failed: \(error)")
            throw error
        }

        let frontierParent = semanticRequest["expected_parent_message_id"] as? String
        log("[E2E \(label)] Frontier prepared: expected_parent_message_id=\(frontierParent ?? "nil") config_rev=\(String(describing: semanticRequest["expected_configuration_revision"]))")

        let frozenPayload = try JSONDecoder().decode(
            AgentCoreJSONValue.self,
            from: JSONSerialization.data(withJSONObject: semanticRequest)
        )
        let bound = try convStore.bindRemoteSubmissionRequest(identity: intent.identity, request: semanticRequest)
        XCTAssertEqual(bound.phase, "bound", "\(label): bound phase must be 'bound'")
        let digest = try XCTUnwrap(bound.request_digest, "\(label): bound request_digest must be non-nil")

        let journalConsumer = try IOSAssistantJournalConsumer(
            provider: provider,
            store: convStore,
            conversationID: conversationID,
            runID: turnIdentity.submissionID,
            assistantID: turnIdentity.assistantMessageID
        )

        let eventStream = provider.generateAgentEventStream(
            input: input,
            boundRequestDigest: digest,
            frozenPayload: frozenPayload
        )

        var sourceAdmitted = false
        var streamedText = ""
        var streamedReasoning = ""
        var toolStarts: [String] = []
        var toolFinishes: [(name: String, isError: Bool, summary: String)] = []
        var permissionRequests: [(requestID: String, tool: String)] = []
        var errors: [String] = []
        var completedEventSeen = false
        var cancelledMidStream = false

        do {
            for try await event in eventStream {
                switch event {
                case .submissionReceipt(let raw):
                    let receipt = try JSONDecoder().decode(
                        IOSSourceSubmissionReceipt.self,
                        from: JSONEncoder().encode(raw)
                    )
                    XCTAssertEqual(receipt.identity, bound.identity, "\(label): receipt identity mismatch")
                    XCTAssertEqual(receipt.request_digest, digest, "\(label): receipt digest mismatch")
                    let accepted = try convStore.acceptRemoteSubmissionReceipt(receipt)
                    log("[E2E \(label)] submissionReceipt accepted: phase=\(accepted.phase) rejection=\(receipt.rejection_code ?? "none")")
                    if accepted.phase == "admitted" {
                        sourceAdmitted = true
                    } else if accepted.phase == "rejected" || accepted.phase == "cancelled" {
                        errors.append(receipt.rejection_code ?? "submission_\(accepted.phase)")
                    }

                case .v2ReasoningDelta(let delta):
                    streamedReasoning += delta

                case .v2TextDelta(let delta):
                    streamedText += delta
                    if let trigger = cancelAfterPartialText,
                       !cancelledMidStream,
                       streamedText.contains(trigger) {
                        cancelledMidStream = true
                        log("[E2E \(label)] Saw partial text '\(streamedText)' -> firing real cancelHostGeneration!")
                        try await provider.cancelHostGeneration(identity: bound.identity)
                        log("[E2E \(label)] cancelHostGeneration succeeded! Waiting for Host SSE stream to terminate...")
                    }

                case .v2StreamReset:
                    streamedText = ""
                    streamedReasoning = ""

                case .v2ToolStarted(let callID, let name, _):
                    log("[E2E \(label)] v2ToolStarted: id=\(callID) name=\(name)")
                    toolStarts.append(name)

                case .v2ToolFinished(let callID, let name, let isError, let summary, _):
                    log("[E2E \(label)] v2ToolFinished: id=\(callID) name=\(name) isError=\(isError) summary=\(summary.prefix(80))")
                    toolFinishes.append((name: name, isError: isError, summary: summary))

                case .v2PermissionRequested(let requestID, let tool, let reason, let allowSessionGrant, let preview, let target, _):
                    log("[E2E \(label)] v2PermissionRequested: id=\(requestID) tool=\(tool) reason=\(reason) sessionGrant=\(allowSessionGrant) preview=\(preview) target=\(target)")
                    permissionRequests.append((requestID: requestID, tool: tool))
                    if autoApprovePermission {
                        try await provider.v2RespondPermission(
                            conversationID: conversationID,
                            requestID: requestID,
                            allow: true,
                            scope: "once"
                        )
                        log("[E2E \(label)] v2RespondPermission(allow_once) sent for id=\(requestID)")
                    }

                case .permissionRequest(let request, _), .delegatedPermissionRequest(let request):
                    print("[E2E \(label)] permissionRequest: id=\(request.id) tool=\(request.toolName)")
                    permissionRequests.append((requestID: request.id, tool: request.toolName))
                    if autoApprovePermission {
                        let payload: [String: Any] = [
                            "request_id": request.id,
                            "session_id": conversationID,
                            "conversation_id": conversationID,
                            "decision": "allow_once",
                            "allow": true,
                            "scope": "once",
                            "protocol_version": WebAgentProvider.hostPermissionProtocolVersion,
                            "nonce": request.nonce ?? "",
                        ]
                        try await provider.submitHostPermissionDecision(payload)
                        print("[E2E \(label)] submitHostPermissionDecision(allow_once) sent for id=\(request.id)")
                    }

                case .assistantJournalCommitted(let hint):
                    try await journalConsumer.receiveHint(hint, terminal: false)

                case .assistantRunTerminalSealed(let hint):
                    try await journalConsumer.receiveHint(hint, terminal: true)
                    log("[E2E \(label)] assistantRunTerminalSealed settled: status=\(journalConsumer.terminalStatus ?? "nil")")

                case .v2TurnCompleted(let sessionID, let finalText, let cancelled, let incomplete):
                    XCTAssertEqual(sessionID, conversationID, "\(label): v2TurnCompleted session mismatch")
                    completedEventSeen = !cancelled && !incomplete
                    log("[E2E \(label)] v2TurnCompleted: finalText=\(finalText.prefix(80))")

                case .error(let message):
                    log("[E2E \(label)] SSE error event: \(message)")
                    errors.append(message)

                default:
                    break
                }
            }
        } catch {
            log("[E2E \(label)] Stream threw error: \(error)")
            errors.append(error.localizedDescription)
        }

        // If stream ended without inline admission receipt, check Host submissionReceipt endpoint
        if !sourceAdmitted && !cancelledMidStream {
            if let observed = try? await provider.submissionReceipt(identity: bound.identity, digest: digest, cancel: false) {
                let accepted = try convStore.acceptRemoteSubmissionReceipt(observed)
                print("[E2E \(label)] Fallback submissionReceipt: phase=\(accepted.phase) rejection=\(observed.rejection_code ?? "none")")
                sourceAdmitted = accepted.phase == "admitted"
            }
        }

        // Try to settle terminal seal if not yet settled (including after error or cancel!)
        if sourceAdmitted && journalConsumer.terminalResult == nil {
            do {
                log("[E2E \(label)] Calling recoverTerminal()...")
                let settled = try await journalConsumer.recoverTerminal()
                log("[E2E \(label)] recoverTerminal() -> \(settled) status=\(journalConsumer.terminalStatus ?? "nil")")
            } catch {
                log("[E2E \(label)] recoverTerminal() threw: \(error)")
            }
        }

        return TurnOutcome(
            identity: turnIdentity,
            boundIdentity: bound.identity,
            requestDigest: digest,
            expectedParentMessageID: frontierParent,
            sourceAdmitted: sourceAdmitted,
            streamedText: streamedText,
            streamedReasoning: streamedReasoning,
            toolStarts: toolStarts,
            toolFinishes: toolFinishes,
            permissionRequests: permissionRequests,
            errors: errors,
            terminalStatus: journalConsumer.terminalStatus,
            completedEventSeen: completedEventSeen
        )
    }

    @MainActor
    func testRealSevenTurnComplexMultiTurnAgainstLiveRustHost() async throws {
        let cfg = try loadLiveConfigOrSkip()
        let baseURL = try XCTUnwrap(URL(string: cfg.base_url), "Invalid base_url: \(cfg.base_url)")

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-real-7turn-e2e-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: tempDir) }

        let databaseURL = tempDir.appendingPathComponent("ios-client.sqlite")
        let runtime = try IOSApplicationRuntime(databaseURL: databaseURL)
        let convStore = try LocalConversationStore(applicationRuntime: runtime)
        let conversationID = try convStore.createConversation(title: "Real 7-Turn E2E", language: "en").id
        let convIDStr = conversationID.uuidString

        let clientID = "ios-e2e-\(UUID().uuidString.lowercased())"
        let provider = WebAgentProvider(config: WebAgentProvider.Config(
            baseURL: baseURL,
            token: cfg.access_token,
            model: cfg.model,
            expectedHostId: cfg.host_id,
            clientId: clientID
        ))

        print("=== STARTING REAL 7-TURN iOS-Swift <-> LIVE Rust nola server E2E ===")
        print("Host: \(cfg.base_url) host_id=\(cfg.host_id) conversation_id=\(convIDStr) client_id=\(clientID)")

        // =========================================================================
        // TURN 1: Reasoning + text streaming + frontier (parent == nil) + journal
        // =========================================================================
        let t1 = try await runRealRemoteTurn(
            label: "TURN_1",
            prompt: "TURN_1 hello",
            provider: provider,
            runtime: runtime,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: nil
        )
        XCTAssertNil(t1.expectedParentMessageID, "Turn 1 frontier expected_parent_message_id must be nil")
        XCTAssertTrue(t1.sourceAdmitted, "Turn 1 must receive admitted submissionReceipt")
        XCTAssertTrue(t1.streamedText.contains("Turn 1: hello from real host"), "Turn 1 streamed text mismatch: \(t1.streamedText)")
        XCTAssertTrue(t1.errors.isEmpty, "Turn 1 must have no errors: \(t1.errors)")
        XCTAssertNotNil(t1.terminalStatus, "Turn 1 must settle durable terminal seal")

        let conv1 = try runtime.loadConversation(id: convIDStr)
        let witness1 = try XCTUnwrap(
            try convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv1?.messages.last),
            "Turn 1 must yield a confirmedTerminalOwner in local Core"
        )
        XCTAssertEqual(witness1.assistant_message_id, t1.identity.assistantMessageID, "Turn 1 confirmedTerminalOwner assistant_message_id must match")
        print("[E2E PASS] TURN_1 verified: parent=nil, admitted=true, text='\(t1.streamedText)', witness=\(witness1.assistant_message_id)")

        // =========================================================================
        // TURN 2: Multi-turn frontier chaining (parent == turn1.assistant_message_id)
        // =========================================================================
        let t2 = try await runRealRemoteTurn(
            label: "TURN_2",
            prompt: "TURN_2 follow up",
            provider: provider,
            runtime: runtime,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness1
        )
        XCTAssertEqual(
            t2.expectedParentMessageID,
            t1.identity.assistantMessageID,
            "Turn 2 frontier expected_parent_message_id must equal Turn 1 assistant_message_id!"
        )
        XCTAssertTrue(t2.sourceAdmitted, "Turn 2 must receive admitted submissionReceipt")
        XCTAssertTrue(t2.streamedText.contains("Turn 2: multi-turn frontier passed"), "Turn 2 streamed text mismatch: \(t2.streamedText)")
        XCTAssertTrue(t2.errors.isEmpty, "Turn 2 must have no errors: \(t2.errors)")
        XCTAssertNotNil(t2.terminalStatus, "Turn 2 must settle durable terminal seal")

        let conv2 = try runtime.loadConversation(id: convIDStr)
        let witness2 = try XCTUnwrap(
            try convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv2?.messages.last),
            "Turn 2 must yield a confirmedTerminalOwner"
        )
        XCTAssertEqual(witness2.assistant_message_id, t2.identity.assistantMessageID)
        print("[E2E PASS] TURN_2 verified: parent=\(t2.expectedParentMessageID ?? "nil"), admitted=true, text='\(t2.streamedText)'")

        // =========================================================================
        // TURN 3: Real `bash` tool call + interactive `cautious` permission approval
        // =========================================================================
        let t3 = try await runRealRemoteTurn(
            label: "TURN_3_TOOL",
            prompt: "TURN_3_TOOL run echo",
            provider: provider,
            runtime: runtime,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness2,
            permissionProfile: "cautious",
            autoApprovePermission: true
        )
        XCTAssertEqual(t3.expectedParentMessageID, t2.identity.assistantMessageID, "Turn 3 parent must equal Turn 2 assistant_message_id")
        XCTAssertTrue(t3.sourceAdmitted, "Turn 3 must be admitted")
        XCTAssertFalse(t3.permissionRequests.isEmpty, "Turn 3 in cautious mode must emit a real permission request for bash")
        XCTAssertTrue(t3.toolStarts.contains("bash"), "Turn 3 must execute bash tool: starts=\(t3.toolStarts)")
        XCTAssertTrue(
            t3.streamedText.contains("Turn 3: tool output confirmed"),
            "Turn 3 must complete with tool output confirmed: \(t3.streamedText)"
        )
        XCTAssertTrue(t3.errors.isEmpty, "Turn 3 must have no errors: \(t3.errors)")
        XCTAssertNotNil(t3.terminalStatus, "Turn 3 must settle durable terminal seal")

        let conv3 = try runtime.loadConversation(id: convIDStr)
        let witness3 = try XCTUnwrap(
            try convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv3?.messages.last),
            "Turn 3 must yield a confirmedTerminalOwner"
        )
        XCTAssertEqual(witness3.assistant_message_id, t3.identity.assistantMessageID)
        print("[E2E PASS] TURN_3_TOOL verified: permissions=\(t3.permissionRequests.count), tools=\(t3.toolStarts), text='\(t3.streamedText)'")

        // =========================================================================
        // TURN 4: Upstream HTTP 500 error -> clean surface, NOT trapped in pending confirmation
        // =========================================================================
        let t4 = try await runRealRemoteTurn(
            label: "TURN_4_ERR",
            prompt: "TURN_4_ERR trigger 500",
            provider: provider,
            runtime: runtime,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness3
        )
        XCTAssertTrue(t4.sourceAdmitted, "Turn 4 should be admitted by Host before upstream LLM returns 500")
        XCTAssertFalse(t4.errors.isEmpty, "Turn 4 must surface the upstream 500 error cleanly")
        XCTAssertTrue(
            t4.errors.contains(where: { $0.contains("simulated_upstream_500") }),
            "Turn 4 must surface simulated_upstream_500: \(t4.errors)"
        )
        XCTAssertFalse(
            t4.errors.contains(where: { $0.contains("protocol violation") }),
            "Turn 4 transient retry status_notice must NOT surface as protocol violation: \(t4.errors)"
        )
        let pendingAfterT4 = try convStore.remoteSubmissionIntent(conversationID: convIDStr)
        print("[E2E TURN_4_ERR] errors=\(t4.errors) terminalStatus=\(t4.terminalStatus ?? "nil") pendingIntent=\(pendingAfterT4?.phase ?? "nil")")
        XCTAssertNotEqual(
            pendingAfterT4?.phase,
            "bound",
            "Turn 4 must NOT leave conversation trapped in 'bound' (Waiting for the Host to confirm)!"
        )
        print("[E2E PASS] TURN_4_ERR verified: error surfaced cleanly without trapping conversation")

        // =========================================================================
        // TURN 5: Immediate recovery after Turn 4 500 error
        // =========================================================================
        let conv4 = try runtime.loadConversation(id: convIDStr)
        let witness4 = try? convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv4?.messages.last)
        let t5 = try await runRealRemoteTurn(
            label: "TURN_5_RECOVER",
            prompt: "TURN_5_RECOVER please work",
            provider: provider,
            runtime: runtime,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness4 ?? witness3
        )
        XCTAssertTrue(t5.sourceAdmitted, "Turn 5 must be admitted immediately after Turn 4 error")
        XCTAssertTrue(t5.streamedText.contains("Turn 5: recovered after 500"), "Turn 5 text mismatch: \(t5.streamedText)")
        XCTAssertTrue(t5.errors.isEmpty, "Turn 5 must have no errors: \(t5.errors)")
        XCTAssertNotNil(t5.terminalStatus, "Turn 5 must settle durable terminal seal")

        let conv5 = try runtime.loadConversation(id: convIDStr)
        let witness5 = try XCTUnwrap(
            try convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv5?.messages.last),
            "Turn 5 must yield a confirmedTerminalOwner"
        )
        XCTAssertEqual(witness5.assistant_message_id, t5.identity.assistantMessageID)
        print("[E2E PASS] TURN_5_RECOVER verified: text='\(t5.streamedText)'")

        // =========================================================================
        // TURN 6: Mid-stream cancellation without hang or 409 conversation_busy
        // =========================================================================
        let cancelStart = Date()
        let t6 = try await runRealRemoteTurn(
            label: "TURN_6_SLOW",
            prompt: "TURN_6_SLOW stream slowly",
            provider: provider,
            runtime: runtime,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness5,
            cancelAfterPartialText: "Turn 6 partial"
        )
        let cancelElapsed = Date().timeIntervalSince(cancelStart)
        XCTAssertTrue(t6.sourceAdmitted, "Turn 6 must be admitted before cancel")
        XCTAssertTrue(t6.streamedText.contains("Turn 6 partial"), "Turn 6 must have received partial text before cancel: \(t6.streamedText)")
        XCTAssertLessThan(cancelElapsed, 5.0, "Turn 6 cancel must complete rapidly without waiting 8s (took \(cancelElapsed)s)")
        print("[E2E PASS] TURN_6_SLOW verified: cancelled in \(String(format: "%.2f", cancelElapsed))s, partial='\(t6.streamedText)'")

        // Wait briefly for server worker teardown if needed, then immediately send Turn 7!
        // =========================================================================
        // TURN 7: Immediate clean turn after mid-stream cancel (no 409 conversation_busy!)
        // =========================================================================
        let conv6 = try runtime.loadConversation(id: convIDStr)
        let witness6 = try? convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv6?.messages.last)
        let t7 = try await runRealRemoteTurn(
            label: "TURN_7_AFTER_CANCEL",
            prompt: "TURN_7_AFTER_CANCEL verify clean",
            provider: provider,
            runtime: runtime,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness6 ?? witness5
        )
        XCTAssertTrue(t7.sourceAdmitted, "Turn 7 must be admitted immediately after Turn 6 cancel (no 409 conversation_busy)")
        XCTAssertTrue(t7.streamedText.contains("Turn 7: clean after cancel"), "Turn 7 text mismatch: \(t7.streamedText)")
        XCTAssertTrue(t7.errors.isEmpty, "Turn 7 must have no errors: \(t7.errors)")
        XCTAssertNotNil(t7.terminalStatus, "Turn 7 must settle durable terminal seal")
        print("[E2E PASS] TURN_7_AFTER_CANCEL verified: text='\(t7.streamedText)'")

        // =========================================================================
        // BONUS: Concurrent Web-client interference on the SAME conversation
        // =========================================================================
        var webReq = URLRequest(url: baseURL.appendingPathComponent("api/chat/conversations/\(convIDStr)/messages"))
        webReq.httpMethod = "POST"
        webReq.setValue("application/json", forHTTPHeaderField: "Content-Type")
        webReq.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        webReq.setValue(cfg.base_url, forHTTPHeaderField: "Origin")
        webReq.setValue("Bearer \(cfg.access_token)", forHTTPHeaderField: "Authorization")
        webReq.httpBody = try JSONSerialization.data(withJSONObject: [
            "content": "WEB_INTERFERENCE from browser",
        ])
        let (webData, webResp) = try await URLSession.shared.data(for: webReq)
        let webHTTP = try XCTUnwrap(webResp as? HTTPURLResponse)
        XCTAssertEqual(webHTTP.statusCode, 200, "Simulated Web client turn must succeed: \(String(data: webData, encoding: .utf8) ?? "")")
        let webBody = String(data: webData, encoding: .utf8) ?? ""
        XCTAssertTrue(webBody.contains("Web interference turn complete"), "Web client SSE must complete cleanly")
        print("[E2E PASS] Concurrent Web-client interference completed on same conversation \(convIDStr)")

        print("=== ALL 7 TURNS + WEB INTERFERENCE PASSED 100% GREEN ===")
    }
}

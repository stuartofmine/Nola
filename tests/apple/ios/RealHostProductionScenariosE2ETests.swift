// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Production-grade, real-life complex chaos E2E suite on iOS Simulator against a live
//   compiled Rust `nola server` over real loopback URLSession HTTP/SSE (zero mocked HTTP layers).
// - Scenarios:
//   1. Permission DENY + Recovery
//   2. Interactive `request_user_input` (Ask User Question) Mid-Turn
//   3. Session-Scoped Permission Grant (`allow_session`) + 2nd Call Auto-Approved
//   4. Mid-Stream Client Disconnect + Reconnect & Journal Recovery (`observeRun` + `recover`)
//   5. Real Image Attachment + CJK/Emoji/Markdown + Multi-Turn Continuity
//   6. Real Host `SIGKILL` Crash Mid-Turn -> Restart on Same `NOLA_HOME` -> Clean Recovery
// - Activation: Reads `/tmp/nola_live_prod_e2e_config.json`. Skips cleanly via `XCTSkip` when absent.

import Foundation
import XCTest
@testable import Nola

final class RealHostProductionScenariosE2ETests: XCTestCase {
    private static let configPath = "/tmp/nola_live_prod_e2e_config.json"
    private static let liveLogPath = "/tmp/nola_live_prod_e2e.log"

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

    private struct LiveProdConfig: Decodable {
        let base_url: String
        let control_url: String
        let host_id: String
        let access_token: String
        let model: String
    }

    private struct RestartControlResponse: Decodable {
        let ok: Bool
        let pid: Int?
        let host_id: String?
        let access_token: String?
        let same_token: Bool?
        let error: String?
    }

    private enum PermissionAction {
        case allowOnce
        case allowSession
        case deny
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
        let permissionRequests: [(requestID: String, tool: String, allowSessionGrant: Bool)]
        let userQuestions: [(requestID: String, question: String, options: [String])]
        let errors: [String]
        let terminalStatus: String?
        let completedEventSeen: Bool
        let droppedMidStream: Bool
        let restartResponse: RestartControlResponse?
    }

    private func loadLiveConfigOrSkip() throws -> LiveProdConfig {
        let url = URL(fileURLWithPath: Self.configPath)
        guard FileManager.default.fileExists(atPath: url.path) else {
            throw XCTSkip("Live Prod Rust Host E2E config not present at \(Self.configPath)")
        }
        let data = try Data(contentsOf: url)
        return try JSONDecoder().decode(LiveProdConfig.self, from: data)
    }

    private func makeModelInput(
        prompt: String,
        conversationID: String,
        identity: IOSCanonicalAgentTurnIdentity,
        expectedParentMessageID: String?,
        permissionProfile: String = "cautious",
        attachments: [ModelInput.Attachment] = []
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
            userPrefs: prefs,
            attachments: attachments
        )
    }

    private func triggerHostKillAndRestart(controlURL: URL) async throws -> RestartControlResponse {
        var req = URLRequest(url: controlURL.appendingPathComponent("__control/kill_and_restart_host"))
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let (data, resp) = try await URLSession.shared.data(for: req)
        let http = try XCTUnwrap(resp as? HTTPURLResponse)
        XCTAssertEqual(http.statusCode, 200, "kill_and_restart_host control endpoint failed: \(String(data: data, encoding: .utf8) ?? "")")
        return try JSONDecoder().decode(RestartControlResponse.self, from: data)
    }

    private func waitForHostHealth(baseURL: URL, accessToken: String, timeoutSeconds: TimeInterval = 15.0) async throws {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while Date() < deadline {
            var req = URLRequest(url: baseURL.appendingPathComponent("api/mobile/agent/settings"))
            if var comps = URLComponents(url: req.url!, resolvingAgainstBaseURL: false) {
                comps.queryItems = [URLQueryItem(name: "view", value: "models")]
                req.url = comps.url
            }
            req.setValue("Bearer \(accessToken)", forHTTPHeaderField: "Authorization")
            if let (_, resp) = try? await URLSession.shared.data(for: req),
               let http = resp as? HTTPURLResponse,
               (200...299).contains(http.statusCode) {
                return
            }
            try await Task.sleep(nanoseconds: 250_000_000)
        }
        XCTFail("Host did not become healthy within \(timeoutSeconds)s after restart")
    }

    @MainActor
    private func runRealRemoteTurn(
        label: String,
        prompt: String,
        provider: WebAgentProvider,
        convStore: LocalConversationStore,
        conversationID: String,
        sourceWitness: IOSConfirmedTerminalOwner?,
        expectedParentOverride: String? = nil,
        permissionProfile: String = "cautious",
        permissionAction: PermissionAction = .allowOnce,
        userQuestionAnswer: String? = nil,
        attachments: [ModelInput.Attachment] = [],
        dropStreamAfterPartialText: String? = nil,
        killHostAfterPartialText: String? = nil,
        controlURL: URL? = nil,
        autoRecoverTerminal: Bool = true
    ) async throws -> TurnOutcome {
        let hostID = try XCTUnwrap(provider.journalSourceHostID, "\(label): provider must have journalSourceHostID")
        let clientID = provider.observationClientID
        let turnIdentity = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())

        log("[PROD \(label)] Preparing remote submission: submission_id=\(turnIdentity.submissionID) assistant_id=\(turnIdentity.assistantMessageID) sourceWitness=\(sourceWitness?.assistant_message_id ?? "nil")")

        try convStore.prepareRemoteSubmission(.init(
            sourceHostID: hostID,
            clientID: clientID,
            conversationID: conversationID,
            conversationTitle: "Real Prod 6-Scenario E2E",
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
            permissionProfile: permissionProfile,
            attachments: attachments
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
            log("[PROD \(label)] prepareHostToolPlan failed: \(error)")
            throw error
        }

        let frontierParent = semanticRequest["expected_parent_message_id"] as? String
        log("[PROD \(label)] Frontier prepared: expected_parent_message_id=\(frontierParent ?? "nil") config_rev=\(String(describing: semanticRequest["expected_configuration_revision"]))")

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
        var permissionRequests: [(requestID: String, tool: String, allowSessionGrant: Bool)] = []
        var userQuestions: [(requestID: String, question: String, options: [String])] = []
        var errors: [String] = []
        var completedEventSeen = false
        var droppedMidStream = false
        var restartTriggered = false
        var restartResponse: RestartControlResponse?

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
                    log("[PROD \(label)] submissionReceipt accepted: phase=\(accepted.phase) rejection=\(receipt.rejection_code ?? "none")")
                    if accepted.phase == "admitted" {
                        sourceAdmitted = true
                    } else if accepted.phase == "rejected" || accepted.phase == "cancelled" {
                        errors.append(receipt.rejection_code ?? "submission_\(accepted.phase)")
                    }

                case .v2ReasoningDelta(let delta):
                    streamedReasoning += delta

                case .v2TextDelta(let delta):
                    streamedText += delta
                    if let dropTrigger = dropStreamAfterPartialText,
                       !droppedMidStream,
                       streamedText.contains(dropTrigger) {
                        droppedMidStream = true
                        log("[PROD \(label)] Saw partial text '\(streamedText)' -> DROPPING SSE stream reader (simulating client disconnect without cancel)!")
                        break
                    }
                    if let crashTrigger = killHostAfterPartialText,
                       !restartTriggered,
                       let controlURL,
                       streamedText.contains(crashTrigger) {
                        restartTriggered = true
                        log("[PROD \(label)] Saw partial text '\(streamedText)' -> firing SIGKILL & restart via control endpoint!")
                        restartResponse = try await triggerHostKillAndRestart(controlURL: controlURL)
                        log("[PROD \(label)] Host restarted: ok=\(restartResponse?.ok ?? false) pid=\(restartResponse?.pid ?? -1) same_token=\(restartResponse?.same_token ?? false)")
                        break
                    }

                case .v2StreamReset:
                    streamedText = ""
                    streamedReasoning = ""

                case .v2ToolStarted(let callID, let name, _):
                    log("[PROD \(label)] v2ToolStarted: id=\(callID) name=\(name)")
                    toolStarts.append(name)

                case .v2ToolFinished(let callID, let name, let isError, let summary, _):
                    log("[PROD \(label)] v2ToolFinished: id=\(callID) name=\(name) isError=\(isError) summary=\(summary.prefix(100))")
                    toolFinishes.append((name: name, isError: isError, summary: summary))

                case .v2PermissionRequested(let requestID, let tool, let reason, let allowSessionGrant, let preview, let target, _):
                    log("[PROD \(label)] v2PermissionRequested: id=\(requestID) tool=\(tool) allowSession=\(allowSessionGrant) target=\(target) preview=\(preview.prefix(60)) reason=\(reason.prefix(60))")
                    permissionRequests.append((requestID: requestID, tool: tool, allowSessionGrant: allowSessionGrant))
                    switch permissionAction {
                    case .allowOnce:
                        try await provider.v2RespondPermission(
                            conversationID: conversationID,
                            requestID: requestID,
                            allow: true,
                            scope: "once"
                        )
                        log("[PROD \(label)] v2RespondPermission(allow=true, scope=once) sent for id=\(requestID)")
                    case .allowSession:
                        try await provider.v2RespondPermission(
                            conversationID: conversationID,
                            requestID: requestID,
                            allow: true,
                            scope: "session"
                        )
                        log("[PROD \(label)] v2RespondPermission(allow=true, scope=session) sent for id=\(requestID)")
                    case .deny:
                        try await provider.v2RespondPermission(
                            conversationID: conversationID,
                            requestID: requestID,
                            allow: false,
                            scope: "once"
                        )
                        log("[PROD \(label)] v2RespondPermission(allow=false, scope=once) [DENY] sent for id=\(requestID)")
                    }

                case .v2UserQuestion(let requestID, let question, let options):
                    log("[PROD \(label)] v2UserQuestion: id=\(requestID) question='\(question)' options=\(options)")
                    userQuestions.append((requestID: requestID, question: question, options: options))
                    if let answer = userQuestionAnswer {
                        try await provider.v2RespondUserInput(
                            conversationID: conversationID,
                            requestID: requestID,
                            answer: answer
                        )
                        log("[PROD \(label)] v2RespondUserInput(answer='\(answer)') sent for id=\(requestID)")
                    }

                case .assistantJournalCommitted(let hint):
                    try await journalConsumer.receiveHint(hint, terminal: false)

                case .assistantRunTerminalSealed(let hint):
                    try await journalConsumer.receiveHint(hint, terminal: true)
                    log("[PROD \(label)] assistantRunTerminalSealed settled: status=\(journalConsumer.terminalStatus ?? "nil")")

                case .v2TurnCompleted(let sessionID, let finalText, let cancelled, let incomplete):
                    XCTAssertEqual(sessionID, conversationID, "\(label): v2TurnCompleted session mismatch")
                    completedEventSeen = !cancelled && !incomplete
                    log("[PROD \(label)] v2TurnCompleted: finalText=\(finalText.prefix(100))")

                case .error(let message):
                    log("[PROD \(label)] SSE error event: \(message)")
                    errors.append(message)

                default:
                    break
                }

                if droppedMidStream || restartTriggered {
                    break
                }
            }
        } catch {
            log("[PROD \(label)] Stream threw error: \(error)")
            errors.append(error.localizedDescription)
        }

        if autoRecoverTerminal && !droppedMidStream && !restartTriggered {
            if !sourceAdmitted {
                if let observed = try? await provider.submissionReceipt(identity: bound.identity, digest: digest, cancel: false) {
                    let accepted = try convStore.acceptRemoteSubmissionReceipt(observed)
                    log("[PROD \(label)] Fallback submissionReceipt: phase=\(accepted.phase)")
                    sourceAdmitted = accepted.phase == "admitted"
                }
            }
            if sourceAdmitted && journalConsumer.terminalResult == nil {
                do {
                    log("[PROD \(label)] Calling recoverTerminal()...")
                    let settled = try await journalConsumer.recoverTerminal()
                    log("[PROD \(label)] recoverTerminal() -> \(settled) status=\(journalConsumer.terminalStatus ?? "nil")")
                } catch {
                    log("[PROD \(label)] recoverTerminal() threw: \(error)")
                }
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
            userQuestions: userQuestions,
            errors: errors,
            terminalStatus: journalConsumer.terminalStatus,
            completedEventSeen: completedEventSeen,
            droppedMidStream: droppedMidStream,
            restartResponse: restartResponse
        )
    }

    @MainActor
    func testRealSixProductionChaosScenariosAgainstLiveRustHost() async throws {
        let cfg = try loadLiveConfigOrSkip()
        let baseURL = try XCTUnwrap(URL(string: cfg.base_url), "Invalid base_url: \(cfg.base_url)")
        let controlURL = try XCTUnwrap(URL(string: cfg.control_url), "Invalid control_url: \(cfg.control_url)")

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-real-prod-6scenarios-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: tempDir) }

        let databaseURL = tempDir.appendingPathComponent("ios-prod-client.sqlite")
        let runtime = try IOSApplicationRuntime(databaseURL: databaseURL)
        let convStore = try LocalConversationStore(applicationRuntime: runtime)
        let conversationID = try convStore.createConversation(title: "Real Prod 6-Scenario E2E", language: "en").id
        let convIDStr = conversationID.uuidString

        let clientID = "ios-prod-e2e-\(UUID().uuidString.lowercased())"
        var provider = WebAgentProvider(config: WebAgentProvider.Config(
            baseURL: baseURL,
            token: cfg.access_token,
            model: cfg.model,
            expectedHostId: cfg.host_id,
            clientId: clientID
        ))

        log("=== STARTING 6 PRODUCTION CHAOS SCENARIOS (iOS Simulator <-> LIVE Rust nola server) ===")
        log("Host: \(cfg.base_url) control=\(cfg.control_url) host_id=\(cfg.host_id) conv=\(convIDStr)")

        // =========================================================================
        // SCENARIO 1 — Permission DENY + Recovery
        // =========================================================================
        log("--- SCENARIO 1: Permission DENY + Recovery ---")
        let s1 = try await runRealRemoteTurn(
            label: "S1_DENY_TOOL",
            prompt: "PROD_DENY_TOOL run bash",
            provider: provider,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: nil,
            permissionProfile: "cautious",
            permissionAction: .deny
        )
        XCTAssertTrue(s1.sourceAdmitted, "S1 must be admitted")
        XCTAssertEqual(s1.permissionRequests.count, 1, "S1 must emit exactly 1 permission request: \(s1.permissionRequests)")
        XCTAssertTrue(
            s1.toolFinishes.allSatisfy { $0.isError || !$0.summary.contains("SHOULD_NOT_RUN_DENIED") },
            "S1 denied bash tool must NOT execute successfully: \(s1.toolFinishes)"
        )
        XCTAssertTrue(
            s1.streamedText.contains("Understood, command was denied"),
            "S1 LLM must handle denial cleanly: '\(s1.streamedText)'"
        )
        XCTAssertTrue(s1.errors.isEmpty, "S1 must have no errors: \(s1.errors)")
        XCTAssertEqual(s1.terminalStatus, "sealed", "S1 must seal cleanly")

        let conv1 = try runtime.loadConversation(id: convIDStr)
        let witness1 = try XCTUnwrap(
            try convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv1?.messages.last),
            "S1 must yield a confirmedTerminalOwner"
        )
        XCTAssertEqual(witness1.assistant_message_id, s1.identity.assistantMessageID)
        log("[PASS SCENARIO 1] Permission DENY + Recovery verified: perms=\(s1.permissionRequests.count) text='\(s1.streamedText)' witness=\(witness1.assistant_message_id)")

        // =========================================================================
        // SCENARIO 2 — Interactive `request_user_input` Mid-Turn
        // =========================================================================
        log("--- SCENARIO 2: Interactive request_user_input Mid-Turn ---")
        let s2 = try await runRealRemoteTurn(
            label: "S2_USER_QUESTION",
            prompt: "PROD_USER_QUESTION ask target",
            provider: provider,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness1,
            permissionProfile: "cautious",
            userQuestionAnswer: "iOS"
        )
        XCTAssertEqual(s2.expectedParentMessageID, s1.identity.assistantMessageID, "S2 frontier parent must match S1")
        XCTAssertTrue(s2.sourceAdmitted, "S2 must be admitted")
        XCTAssertEqual(s2.userQuestions.count, 1, "S2 must emit exactly 1 v2UserQuestion event: \(s2.userQuestions)")
        XCTAssertEqual(s2.userQuestions.first?.question, "Which target?")
        XCTAssertEqual(s2.userQuestions.first?.options, ["iOS", "macOS"])
        XCTAssertTrue(
            s2.streamedText.contains("Proceeding with target: iOS"),
            "S2 must resume with answer 'iOS' and complete cleanly: '\(s2.streamedText)'"
        )
        XCTAssertTrue(s2.errors.isEmpty, "S2 must have no errors: \(s2.errors)")
        XCTAssertEqual(s2.terminalStatus, "sealed", "S2 must seal cleanly")

        let conv2 = try runtime.loadConversation(id: convIDStr)
        let witness2 = try XCTUnwrap(
            try convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv2?.messages.last),
            "S2 must yield a confirmedTerminalOwner"
        )
        XCTAssertEqual(witness2.assistant_message_id, s2.identity.assistantMessageID)
        log("[PASS SCENARIO 2] Interactive request_user_input verified: questions=\(s2.userQuestions.count) text='\(s2.streamedText)'")

        // =========================================================================
        // SCENARIO 3 — Session-Scoped Permission Grant (`allow_session`)
        // =========================================================================
        log("--- SCENARIO 3: Session-Scoped Permission Grant (allow_session) ---")
        let s3 = try await runRealRemoteTurn(
            label: "S3_ALLOW_SESSION",
            prompt: "PROD_ALLOW_SESSION run twice",
            provider: provider,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness2,
            permissionProfile: "cautious",
            permissionAction: .allowSession
        )
        XCTAssertEqual(s3.expectedParentMessageID, s2.identity.assistantMessageID, "S3 frontier parent must match S2")
        XCTAssertTrue(s3.sourceAdmitted, "S3 must be admitted")
        XCTAssertEqual(
            s3.permissionRequests.count,
            1,
            "S3 must emit ONLY 1 permission prompt (2nd identical bash call must be auto-approved by session grant!): got \(s3.permissionRequests.count)"
        )
        XCTAssertEqual(
            s3.toolStarts.filter { $0 == "bash" }.count,
            2,
            "S3 must execute BOTH bash calls: starts=\(s3.toolStarts)"
        )
        XCTAssertEqual(
            s3.toolFinishes.filter { $0.name == "bash" && !$0.isError }.count,
            2,
            "S3 both bash calls must finish without error: finishes=\(s3.toolFinishes)"
        )
        XCTAssertTrue(
            s3.streamedText.contains("Both session-granted commands succeeded (okCount=2)"),
            "S3 text mismatch: '\(s3.streamedText)'"
        )
        XCTAssertTrue(s3.errors.isEmpty, "S3 must have no errors: \(s3.errors)")
        XCTAssertEqual(s3.terminalStatus, "sealed", "S3 must seal cleanly")

        let conv3 = try runtime.loadConversation(id: convIDStr)
        let witness3 = try XCTUnwrap(
            try convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv3?.messages.last),
            "S3 must yield a confirmedTerminalOwner"
        )
        XCTAssertEqual(witness3.assistant_message_id, s3.identity.assistantMessageID)
        log("[PASS SCENARIO 3] Session-Scoped Grant verified: perms=\(s3.permissionRequests.count), bashRuns=2, text='\(s3.streamedText)'")

        // =========================================================================
        // SCENARIO 4 — Mid-Stream Client Disconnect + Reconnect & Journal Recovery
        // =========================================================================
        log("--- SCENARIO 4: Mid-Stream Client Disconnect + Reconnect & Journal Recovery ---")
        let s4 = try await runRealRemoteTurn(
            label: "S4_DISCONNECT_RECOVER",
            prompt: "PROD_DISCONNECT_RECOVER stream slowly",
            provider: provider,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness3,
            dropStreamAfterPartialText: "Chunk 1",
            autoRecoverTerminal: false
        )
        XCTAssertEqual(s4.expectedParentMessageID, s3.identity.assistantMessageID, "S4 frontier parent must match S3")
        XCTAssertTrue(s4.sourceAdmitted, "S4 must be admitted before client drop")
        XCTAssertTrue(s4.droppedMidStream, "S4 must have dropped SSE stream right after 'Chunk 1'")
        XCTAssertFalse(s4.streamedText.contains("Chunk 2 complete"), "S4 dropped stream must NOT have seen Chunk 2 yet: '\(s4.streamedText)'")

        log("[PROD S4] Waiting 2.3s for Host to finish background turn after client disconnect...")
        try await Task.sleep(nanoseconds: 2_300_000_000)

        let rawObs4 = try await provider.observeRun(IOSRunObservationRequest(
            conversation: convIDStr,
            host: cfg.host_id,
            client: clientID,
            expectedRunID: s4.identity.submissionID,
            assistantID: s4.identity.assistantMessageID
        ))
        let obs4 = try XCTUnwrap(rawObs4, "S4 observeRun must return a valid run observation")
        try obs4.validate(conversation: convIDStr, client: clientID, previous: nil)
        log("[PROD S4] observeRun result: status=\(obs4.status) worker=\(obs4.worker.state) recovery=\(obs4.recovery) hasSeal=\(obs4.terminal_seal != nil)")
        XCTAssertEqual(obs4.status, "sealed", "S4 background turn should have sealed on Host")
        XCTAssertEqual(obs4.recovery, "terminal", "S4 observation recovery must be terminal")

        let recoveryConsumer4 = try IOSAssistantJournalConsumer(
            provider: provider,
            store: convStore,
            conversationID: convIDStr,
            runID: s4.identity.submissionID,
            assistantID: s4.identity.assistantMessageID
        )
        try await recoveryConsumer4.recover(contextUsage: obs4.context_usage)
        XCTAssertEqual(recoveryConsumer4.terminalStatus, "sealed", "S4 journalConsumer.recover() must settle terminal seal")

        let conv4 = try runtime.loadConversation(id: convIDStr)
        let recoveredMsg4 = try XCTUnwrap(conv4?.messages.last, "S4 recovered conversation must have assistant message")
        let recoveredText4 = recoveredMsg4.parts.map(\.contentText).joined()
        log("[PROD S4] Recovered message from local Core: role=\(recoveredMsg4.role) content='\(recoveredText4)'")
        XCTAssertTrue(
            recoveredText4.contains("Chunk 1 + Chunk 2 complete"),
            "S4 recovered journal content must contain full 'Chunk 1 + Chunk 2 complete': got '\(recoveredText4)'"
        )
        let witness4 = try XCTUnwrap(
            try convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: recoveredMsg4),
            "S4 recovered turn must yield a valid confirmedTerminalOwner for next turn"
        )
        XCTAssertEqual(witness4.assistant_message_id, s4.identity.assistantMessageID)
        log("[PASS SCENARIO 4] Mid-Stream Disconnect + observeRun + Journal Recovery verified: '\(recoveredText4)'")

        // =========================================================================
        // SCENARIO 5 — Real Image Attachment + CJK/Emoji/Markdown + Multi-Turn Continuity
        // =========================================================================
        log("--- SCENARIO 5: Real Image Attachment + CJK/Emoji/Markdown ---")
        let png1x1Base64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
        let imgAttachment = ModelInput.Attachment(
            name: "sample.png",
            mimeType: "image/png",
            base64Data: png1x1Base64
        )
        let s5 = try await runRealRemoteTurn(
            label: "S5_IMAGE_CJK",
            prompt: "PROD_IMAGE_CJK 请分析这张图 🚀",
            provider: provider,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness4,
            attachments: [imgAttachment]
        )
        XCTAssertEqual(s5.expectedParentMessageID, s4.identity.assistantMessageID, "S5 frontier parent must chain cleanly from recovered S4!")
        XCTAssertTrue(s5.sourceAdmitted, "S5 must be admitted")
        XCTAssertTrue(s5.streamedText.contains("图片分析结果 🎨"), "S5 CJK/Emoji/Markdown response mismatch: '\(s5.streamedText)'")
        XCTAssertTrue(s5.streamedText.contains("正常 ✅"), "S5 CJK/Emoji checkmark missing: '\(s5.streamedText)'")
        XCTAssertTrue(s5.errors.isEmpty, "S5 must have no errors: \(s5.errors)")
        XCTAssertEqual(s5.terminalStatus, "sealed", "S5 must seal cleanly")

        let conv5 = try runtime.loadConversation(id: convIDStr)
        let witness5 = try XCTUnwrap(
            try convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv5?.messages.last),
            "S5 must yield a confirmedTerminalOwner"
        )
        XCTAssertEqual(witness5.assistant_message_id, s5.identity.assistantMessageID)
        log("[PASS SCENARIO 5] Real Image + CJK/Emoji/Markdown + Continuity verified: '\(s5.streamedText.replacingOccurrences(of: "\n", with: " "))'")

        // =========================================================================
        // SCENARIO 6 — Real Host `SIGKILL` Crash Mid-Turn -> Restart on Same `NOLA_HOME` -> Clean Recovery
        // =========================================================================
        log("--- SCENARIO 6: Real Host SIGKILL Crash Mid-Turn -> Restart -> Clean Recovery ---")
        let s6Crash = try await runRealRemoteTurn(
            label: "S6_HOST_CRASH",
            prompt: "PROD_HOST_CRASH stream then die",
            provider: provider,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness5,
            killHostAfterPartialText: "Before crash",
            controlURL: controlURL,
            autoRecoverTerminal: false
        )
        XCTAssertEqual(s6Crash.expectedParentMessageID, s5.identity.assistantMessageID, "S6 frontier parent must match S5")
        XCTAssertTrue(s6Crash.sourceAdmitted, "S6 must be admitted before crash")
        XCTAssertTrue(s6Crash.streamedText.contains("Before crash"), "S6 must have received partial text before crash: '\(s6Crash.streamedText)'")
        let restart = try XCTUnwrap(s6Crash.restartResponse, "S6 must have triggered host SIGKILL + restart")
        XCTAssertTrue(restart.ok, "Host restart control call must succeed: \(restart.error ?? "none")")
        XCTAssertEqual(restart.host_id, cfg.host_id, "Restarted Host on same NOLA_HOME must preserve host_id")

        let activeToken = restart.access_token ?? cfg.access_token
        log("[PROD S6] Restarted Host same_token=\(restart.same_token ?? false); waiting for health check...")
        try await waitForHostHealth(baseURL: baseURL, accessToken: activeToken)

        if activeToken != cfg.access_token {
            log("[PROD S6] Updating provider with restarted Host access_token")
            provider = WebAgentProvider(config: WebAgentProvider.Config(
                baseURL: baseURL,
                token: activeToken,
                model: cfg.model,
                expectedHostId: cfg.host_id,
                clientId: clientID
            ))
        }

        // Observe the crashed run after Host restart
        let obs6 = try await provider.observeRun(IOSRunObservationRequest(
            conversation: convIDStr,
            host: cfg.host_id,
            client: clientID,
            expectedRunID: s6Crash.identity.submissionID,
            assistantID: s6Crash.identity.assistantMessageID
        ))
        log("[PROD S6] Post-crash observeRun: status=\(obs6?.status ?? "nil") worker=\(obs6?.worker.state ?? "nil") recovery=\(obs6?.recovery ?? "nil") can_submit=\(obs6?.can_submit ?? false) hasSeal=\(obs6?.terminal_seal != nil)")
        if let obs6 {
            try obs6.validate(conversation: convIDStr, client: clientID, previous: nil)
            XCTAssertNotEqual(obs6.worker.state, "running", "After SIGKILL + restart, worker MUST NOT be stuck in 'running' state!")
            XCTAssertTrue(
                obs6.worker.state == "absent" || obs6.status == "sealed" || obs6.recovery == "resume_required" || obs6.recovery == "terminal",
                "Post-crash observation must cleanly report absent/resume_required/terminal: worker=\(obs6.worker.state) recovery=\(obs6.recovery)"
            )
            // If the Host sealed or persisted partial journal on restart, recover it locally
            if obs6.terminal_seal != nil {
                let consumer6 = try IOSAssistantJournalConsumer(
                    provider: provider,
                    store: convStore,
                    conversationID: convIDStr,
                    runID: s6Crash.identity.submissionID,
                    assistantID: s6Crash.identity.assistantMessageID
                )
                try? await consumer6.recover(contextUsage: obs6.context_usage)
            }
        }

        // Now send a fresh turn on the SAME conversation -> must NOT hit permanent 409 conversation_busy!
        let conv6After = try runtime.loadConversation(id: convIDStr)
        let witness6 = try? convStore.confirmedTerminalOwner(conversationID: convIDStr, observedMessage: conv6After?.messages.last)
        let s6After = try await runRealRemoteTurn(
            label: "S6_AFTER_CRASH",
            prompt: "PROD_AFTER_CRASH verify clean recovery",
            provider: provider,
            convStore: convStore,
            conversationID: convIDStr,
            sourceWitness: witness6 ?? witness5
        )
        XCTAssertTrue(s6After.sourceAdmitted, "S6_AFTER_CRASH must be admitted cleanly (no permanent 409 conversation_busy!)")
        XCTAssertTrue(
            s6After.streamedText.contains("After crash recovery succeeded cleanly!"),
            "S6_AFTER_CRASH text mismatch: '\(s6After.streamedText)'"
        )
        XCTAssertTrue(s6After.errors.isEmpty, "S6_AFTER_CRASH must have no errors: \(s6After.errors)")
        XCTAssertEqual(s6After.terminalStatus, "sealed", "S6_AFTER_CRASH must seal cleanly")
        log("[PASS SCENARIO 6] Real Host SIGKILL Crash -> Restart -> Clean Recovery verified: text='\(s6After.streamedText)'")

        log("=== ALL 6 PRODUCTION CHAOS SCENARIOS PASSED 100% GREEN ===")
    }

    @MainActor
    func testRealOnDeviceBotConversationLifecycleAndModelPersistenceE2E() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-ios-bot-e2e-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let dbURL = tempDir.appendingPathComponent("nola.sqlite")
        let runtime = try IOSApplicationRuntime(databaseURL: dbURL)
        let convStore = try LocalConversationStore(applicationRuntime: runtime)

        // 1. Save a real remote model profile into the canonical SQLite store.
        let profileID = "e2e-bot-remote-model"
        let sourceJSON = #"{"baseURL":"https://api.example.com/v1","wireProtocol":"chat_completions"}"#
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        try runtime.upsertModelProfile(.init(
            id: profileID,
            displayName: "GPT 5.4 E2E",
            provider: "openai",
            modelName: "gpt-5.4",
            runtime: "remote",
            sourceJSON: sourceJSON,
            parametersJSON: "{}",
            selected: true,
            enabled: true,
            revision: 1,
            createdAtMs: nowMs,
            updatedAtMs: nowMs,
            deletedAtMs: nil
        ))
        let available = try ModelSelectionManager.availableModels(using: runtime)
        let model = try XCTUnwrap(available.first(where: { $0.id == profileID }), "Saved remote model must appear in availableModels")

        // 2. Create a standalone on-device Bot with custom avatar image & dedicated model_override.
        let tinyJPEG = "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAABAAEBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAACf/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AVN//2Q=="
        nonisolated struct BotUpsertCmd: Encodable, Sendable {
            let type = "bot_upsert"
            let name: String
            let description: String
            let avatar_color: String
            let avatar_image: String
            let mobile_accessible = true
            let model_override: String
            let permission_profile = "workspace_auto"
        }
        nonisolated struct BotUpsertResp: Decodable, Sendable {
            nonisolated struct Bot: Decodable, Sendable { let id: String; let name: String; let workspace_path: String }
            let bot: Bot
        }
        let createdBot: BotUpsertResp = try await runtime.executeMutationAsync(BotUpsertCmd(
            name: "ArchitectBot",
            description: "Long-lived iOS Bot",
            avatar_color: "blue",
            avatar_image: tinyJPEG,
            model_override: profileID
        ))
        let botID = createdBot.bot.id
        XCTAssertTrue(FileManager.default.fileExists(atPath: createdBot.bot.workspace_path), "Bot workspace must be created inside writable iOS sandbox")

        // 3. Create Bot conversation -> returns lowercase UUID string.
        nonisolated struct BotConvCreateCmd: Encodable, Sendable { let type = "bot_conversation_create"; let bot_id: String }
        nonisolated struct BotConvCreateResp: Decodable, Sendable { let conversation_id: String }
        let createdConv: BotConvCreateResp = try await runtime.executeMutationAsync(BotConvCreateCmd(bot_id: botID))
        let convUUID = try XCTUnwrap(UUID(uuidString: createdConv.conversation_id))
        XCTAssertNotEqual(createdConv.conversation_id, convUUID.uuidString, "Verify lowercase Rust UUID vs uppercase Swift UUID")

        // 4. Bind model via CoreConversationStore (exact same path as SettingsView.startConversation).
        let defaultParams = ModelParametersStore.shared.loadParameters(for: model.id, isLocal: model.isLocal)
        try convStore.selectConversationModel(conversationID: convUUID, model: model, initialParameters: defaultParams)

        // 5. Load Conversation via CoreConversationStore (exact same path as ChatView.loadConversationState).
        let loaded1 = try XCTUnwrap(convStore.getConversation(conversationId: convUUID))
        XCTAssertEqual(loaded1.botIdentity?.id, botID, "Conversation.botIdentity.id must be populated")
        XCTAssertEqual(loaded1.botIdentity?.name, "ArchitectBot", "Conversation.botIdentity.name must be populated")
        XCTAssertEqual(loaded1.botIdentity?.avatarImage, tinyJPEG, "Conversation.botIdentity.avatarImage must be populated")
        XCTAssertEqual(loaded1.botModelOverride, profileID, "Conversation.botModelOverride must be populated")
        XCTAssertEqual(loaded1.selectedModelInfo?.id, profileID, "Conversation.selectedModelInfo must be populated")
        XCTAssertNil(loaded1.modelUnavailableReason, "Conversation must not report modelUnavailableReason")

        // 6. Verify conversation directory (list_root_conversations) carries live Bot avatar & name.
        let dir1 = try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime)
        let dirRow = try XCTUnwrap(dir1.first(where: { $0.id == convUUID }))
        XCTAssertEqual(dirRow.botReplyIdentity?.id, botID)
        XCTAssertEqual(dirRow.botReplyIdentity?.name, "ArchitectBot")
        XCTAssertEqual(dirRow.botReplyIdentity?.avatarImage, tinyJPEG)

        // 7. Run a REAL on-device CoreAgentTurnPump turn with UPPERCASE convUUID.uuidString
        //    (exact same path as ChatManager+MessageExecution) then exit & re-enter via IOSOpeningHistory.start!
        let pumpReq: [String: Any] = [
            "conversation_id": convUUID.uuidString,
            "run_id": "ios-bot-turn-1",
            "user_message_id": "ios-u1",
            "assistant_message_id": "ios-a1",
            "prompt": "Hello ArchitectBot",
            "resume": true,
            "mobile_safe_builtins": true,
            "publish_live_journal": true,
            "persist_user_message": true,
            "permission_profile": "workspace_auto",
            "stream": true,
            "route": ["mode": "local_host", "model": "local-e2e"],
            "device_tools": []
        ]
        let pump = try XCTUnwrap(
            runtime.withIntelligenceHandle { AppleCoreAgentTurnPump(application: $0, request: pumpReq) },
            "AppleCoreAgentTurnPump must start for Bot conversation"
        )
        var sawCompleted = false
        for _ in 0..<200 {
            guard let ev = pump.poll(waitMs: 100), let kind = ev["kind"] as? String else { continue }
            if kind == "local_model_request", let reqId = ev["request_id"] as? String {
                XCTAssertTrue(pump.respond([
                    "request_id": reqId,
                    "conversation_id": convUUID.uuidString,
                    "kind": "completed",
                    "content": "ArchitectBot reporting in!",
                    "stop_reason": "stop"
                ]))
            } else if kind == "turn_completed" {
                sawCompleted = true
                break
            } else if kind == "turn_failed" {
                XCTFail("CoreAgentTurnPump failed: \(ev)")
                break
            } else if kind == "eof" {
                break
            }
        }
        pump.close()
        XCTAssertTrue(sawCompleted, "On-device Bot turn must complete")

        // Exit & re-enter Bot conversation via IOSOpeningHistory.start (exact ChatView.openHistory path):
        let reopened = try await IOSOpeningHistory.start(owner: convUUID, runtime: runtime).value
        XCTAssertEqual(reopened.messages.count, 2, "Re-entering Bot conversation must display both user and assistant messages, got: \(reopened.messages)")
        XCTAssertEqual(reopened.messages.first?.content, "Hello ArchitectBot")
        XCTAssertEqual(reopened.messages.last?.content, "ArchitectBot reporting in!")

        // 7a. Simulate Turn 1 completion (rename_conversation) and re-read via CoreConversationStore.
        try convStore.updateConversationTitle(conversationId: convUUID, title: "Turn 1 Title")
        let loaded2 = try XCTUnwrap(convStore.getConversation(conversationId: convUUID))
        XCTAssertEqual(loaded2.selectedModelInfo?.id, profileID, "Model must survive Turn 1 rename/reload!")
        XCTAssertEqual(loaded2.botIdentity?.id, botID, "Bot identity must survive Turn 1 rename/reload!")
        XCTAssertEqual(loaded2.botIdentity?.avatarImage, tinyJPEG, "Bot avatar must survive Turn 1 rename/reload!")

        // 7b. Verify live Bot Settings update (name + color) propagates immediately to Conversation & directory!
        nonisolated struct BotRenameCmd: Encodable, Sendable {
            let type = "bot_upsert"
            let id: String
            let name: String
            let avatar_color: String
        }
        let _: BotUpsertResp = try await runtime.executeMutationAsync(
            BotRenameCmd(id: botID, name: "ArchitectBot v2", avatar_color: "purple")
        )
        let loaded3 = try XCTUnwrap(convStore.getConversation(conversationId: convUUID))
        XCTAssertEqual(loaded3.botIdentity?.name, "ArchitectBot v2", "Live Bot rename must propagate to Conversation header")
        XCTAssertEqual(loaded3.botIdentity?.avatarColor, "purple", "Live Bot color update must propagate to Conversation header")
        XCTAssertEqual(loaded3.botIdentity?.avatarImage, tinyJPEG, "Existing Bot avatar must be preserved across partial updates")

        // 7c. Verify rendered AppleConversationSignature & ChatTopBar receive non-nil Bot identity
        let botSig = AppleConversationSignature(botIdentity: loaded3.botIdentity)
        XCTAssertEqual(botSig.botIdentity?.name, "ArchitectBot v2")

        // 8. Delete Bot conversation using UPPERCASE UUID.uuidString -> must delete cleanly.
        try convStore.deleteConversation(conversationId: convUUID)
        let dirAfterDelete = try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime)
        XCTAssertTrue(dirAfterDelete.isEmpty, "Bot conversation must be deleted via uppercase UUID, remaining: \(dirAfterDelete.map(\.id))")

        // 9. Delete Bot itself -> bots_list must be empty.
        nonisolated struct BotDeleteCmd: Encodable, Sendable { let type = "bot_delete"; let bot_id: String }
        nonisolated struct BotDeleteResp: Decodable, Sendable { let deleted: Bool }
        let delBot: BotDeleteResp = try await runtime.executeMutationAsync(BotDeleteCmd(bot_id: botID))
        XCTAssertTrue(delBot.deleted, "Bot must be deletable")
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// Thin iOS bridge onto Rust Core's unified `AgentEngine` multi-step turn pump (`nola_core_agent_turn_*`).

import Foundation

nonisolated struct IOSCoreAgentTurnCallbacks: Sendable {
    let onUserMessageCommitted: @MainActor @Sendable () async -> Void
    let onTextDelta: @MainActor @Sendable (String) -> Void
    let onReasoningDelta: @MainActor @Sendable (String) -> Void
    let onStreamReset: @MainActor @Sendable () -> Void
    let onModelRetry: @MainActor @Sendable (String) -> Void
    let onToolStarted: @MainActor @Sendable (_ callId: String, _ name: String, _ argsPreview: String) -> Void
    let onToolFinished: @MainActor @Sendable (_ callId: String, _ name: String, _ status: HostAgentToolEvent.Status, _ summary: String) -> Void
    let onJournalCommitted: @MainActor @Sendable () async -> Void
    let onApprovalRequest: @MainActor @Sendable (_ request: IOSAgentPermissionRequest, _ expiresAtMs: Int64) async -> AgentCorePermissionDecision
    let onUserQuestion: @MainActor @Sendable (_ requestId: String, _ question: String, _ options: [String]) async -> String?
    var onJournalCursor: (@MainActor @Sendable (IOSAssistantJournalCursor) async -> Bool)? = nil
}

nonisolated struct IOSCoreAgentTurnResult: Sendable {
    let finalText: String
    let cancelled: Bool
    let incomplete: Bool
}

nonisolated struct IOSStaleQueuedMessage: Error {
    static let code = "queued_message_stale"
}

/// The chat went on at the computer, so the edited question is no longer the last one there.
nonisolated struct IOSStaleMessageEdit: LocalizedError {
    static let code = "conversation_revision_conflict"
    var errorDescription: String? { String(localized: "chat.message.editStale") }
}

nonisolated enum IOSCoreAgentTurnRunner {
    private static let rustNativeTools: Set<String> = [
        "web_search", "web_fetch", "conversation_history", "conversation_recall", "memory_search", "memory_store", "memory_delete", "skill_invoke"
    ]

    @MainActor
    static func buildRoutePayload(preparedModel: IOSPreparedRunModel, enableThinking: Bool) -> [String: Any] {
        switch preparedModel.executionSource {
        case .http(let config, let profile):
            let protocolName: String = switch config.wireProtocol {
            case .chatCompletions: "openai_chat"
            case .responses: "openai_responses"
            case .anthropic: "anthropic"
            case .gemini: "gemini"
            }
            var capabilities: [String: Any] = config.executionCapabilities.coreCapabilities
            if let field = config.executionCapabilities.chatOutputTokenField?.explicitKey {
                capabilities["chatOutputTokenField"] = field
            }
            var route: [String: Any] = [
                "protocol": protocolName, "endpoint": config.baseURL.absoluteString,
                "model": config.model, "max_output_tokens": config.maxCompletionTokens,
                "context_window": preparedModel.parameters.maxContextLength,
                "capabilities": capabilities,
            ]
            if profile.chatGPTPlan == nil { route["api_key"] = config.apiKey }
            if config.executionCapabilities.samplingParameters {
                route["temperature"] = config.temperature; route["top_p"] = config.topP
            }
            if enableThinking, config.executionCapabilities.reasoning {
                if let sel = config.reasoningSelection, case .object(let fields) = sel, case .string(let val) = fields["value"], !val.isEmpty {
                    route["reasoning_effort"] = val
                } else if case .string(let val) = config.reasoningSelection, !val.isEmpty {
                    route["reasoning_effort"] = val
                } else {
                    route["reasoning_effort"] = "medium"
                }
            }
            return route
        case .native(let logicalModelID, _):
            return [
                "mode": "local_host", "model": logicalModelID,
                "context_window": preparedModel.parameters.maxContextLength,
                "max_output_tokens": preparedModel.parameters.maxOutputTokens,
            ]
        }
    }

    @MainActor private static var cachedDeviceToolSchemas: [[String: Any]]?

    @MainActor
    static func buildDeviceToolSchemas() -> [[String: Any]] {
        if let cached = cachedDeviceToolSchemas { return cached }
        let out: [[String: Any]] = AgentCoreToolCatalog.deviceTools.compactMap { rawTool in
            guard let data = try? AppleJSONCodec.encoder.encode(rawTool),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let name = obj["name"] as? String, !name.isEmpty,
                  !rustNativeTools.contains(name),
                  IOSAgentHostExecutor.installedToolCapabilities[name] != nil else { return nil }
            let effect = obj["effect"] as? String ?? "read"
            let cap = obj["capability"] as? String ?? ""
            let domain: String = switch cap {
            case "files_read": "files_read"
            case "files_write": "files_write"
            case "network": "network"
            default: effect == "read" ? "system" : "process"
            }
            return [
                "name": name, "description": obj["description"] as? String ?? "",
                "parameters": obj["parameters"] ?? obj["input_schema"] ?? ["type": "object", "properties": [:]],
                "read_only": effect == "read", "domain": domain, "tier": "core",
            ]
        }
        cachedDeviceToolSchemas = out
        return out
    }

    private static let pollQueue = DispatchQueue(label: "com.nola.core-agent-turn.poll", qos: .default, attributes: .concurrent)

    private static func pollNextEvent(pump: AppleCoreAgentTurnPump, journalOwnsText: Bool) async -> [String: Any]? {
        await withCheckedContinuation { cont in
            pollQueue.async {
                let deadline = (DispatchTime.now() + .milliseconds(120)).uptimeNanoseconds
                var event = pump.poll(waitMs: 120)
                // A sparse duplicate token must not wake the actor. Keep the
                // original poll budget and forward every control in FIFO order.
                while journalOwnsText, let kind = event?["kind"] as? String,
                      kind == "text_delta" || kind == "reasoning_delta" {
                    let now = DispatchTime.now().uptimeNanoseconds
                    guard now < deadline else { event = nil; break }
                    let remainingMs = UInt32((deadline - now + 999_999) / 1_000_000)
                    event = pump.poll(waitMs: remainingMs)
                }
                cont.resume(returning: event)
            }
        }
    }

    private static func withActivePump(
        _ pump: AppleCoreAgentTurnPump, operation: () async throws -> IOSCoreAgentTurnResult
    ) async throws -> IOSCoreAgentTurnResult {
        let outcome: Result<IOSCoreAgentTurnResult, Error>
        do {
            outcome = .success(try await withTaskCancellationHandler(operation: operation, onCancel: { pump.cancel() }))
        } catch {
            outcome = .failure(error)
        }
        // The final Rust release joins the worker, including the journal
        // commit and slot release. Keep that wait off the UI actor.
        await Task.detached { pump.close() }.value
        return try outcome.get()
    }

    static func buildSystemBlocks(from contextComponents: [AgentCoreContextComponent]) -> [[String: Any]] {
        contextComponents.enumerated().compactMap { idx, component in
            let text: String
            switch component.content {
            case .string(let raw): text = raw
            default:
                guard let encoded = try? AppleJSONCodec.encoder.encode(component.content),
                      let string = String(data: encoded, encoding: .utf8) else { return nil }
                text = string
            }
            guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            let trimmedID = component.id.trimmingCharacters(in: .whitespacesAndNewlines)
            return ["id": trimmedID.isEmpty ? "context_\(component.kind.rawValue)_\(idx)" : trimmedID, "text": text]
        }
    }

    static func run(
        runtime: IOSApplicationRuntime, conversationID: String, runID: String,
        userMessageID: String, assistantMessageID: String, prompt: String,
        userContentJSON: String? = nil, goalInstruction: AgentCoreJSONValue? = nil,
        queuedMessageID: String? = nil, automationLease: IOSAutomationExecutionLease? = nil, systemPrompt: String,
        attachments: [ModelInput.Attachment] = [], systemBlocks: [[String: Any]] = [],
        route: [String: Any], deviceTools: [[String: Any]],
        healthTool: IOSHealthTool? = nil, dataTools: IOSDataSourceTools? = nil,
        permissionProfile: String? = nil, localModelClient: LLMClient?, hostExecutor: IOSAgentHostExecutor,
        onPumpCreated: @MainActor @Sendable (AppleCoreAgentTurnPump) -> Void,
        callbacks: IOSCoreAgentTurnCallbacks
    ) async throws -> IOSCoreAgentTurnResult {
        var tools = deviceTools.filter { ($0["name"] as? String).flatMap(IOSDataSourceTools.Tool.init(rawValue:)) == nil }
        let sources = await IOSDataSourceTools.local(dataTools, health: healthTool)
        tools += try await sources.schemas(owner: conversationID, runtime: runtime)
        var req: [String: Any] = [
            "conversation_id": conversationID, "run_id": runID, "user_message_id": userMessageID,
            "assistant_message_id": assistantMessageID, "prompt": prompt, "resume": true,
            "mobile_safe_builtins": true, "publish_live_journal": true, "persist_user_message": true,
            "stream": true, "route": route, "device_tools": tools, "locale": ComposerCommand.locale,
            // iOS schedules data sources and tasks itself. Nothing here would ever run a Core automation.
            "disable_builtin_tools": ["automation_manage"],
        ]
        if let permissionProfile, !permissionProfile.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            req["permission_profile"] = permissionProfile
        }
        if let userContentJSON { req["user_content_json"] = userContentJSON }
        if let goalInstruction { req["goal_instruction"] = try goalInstruction.foundationValue() }
        if let queuedMessageID { req["queued_message_id"] = queuedMessageID }
        // Core ties the scheduled run to this turn and records its result.
        if let automationLease {
            req["automation_lease"] = try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(automationLease))
        }
        if !systemPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { req["system_prompt"] = systemPrompt }
        // Preserve the composer order, including duplicate names, in the event and model input.
        if !attachments.isEmpty { req["attachments"] = attachments.map(\.corePayload) }
        if !systemBlocks.isEmpty { req["system_blocks"] = systemBlocks }

        try Task.checkCancellation()
        let requestData = try JSONSerialization.data(withJSONObject: req)
        let usesAccount = (route["model"] as? String)?.hasPrefix("chatgpt-plan:") == true
        // Starting the turn can refresh a token synchronously in Core.
        let pump: AppleCoreAgentTurnPump = try await withCheckedThrowingContinuation { continuation in
            pollQueue.async {
                var startError: IOSChatGPTPlanError?
                let pump = runtime.withStreamHandle { application in
                    AppleCoreAgentTurnPump(application: application, requestData: requestData) { code in
                        if usesAccount { startError = IOSChatGPTPlanError(coreCode: code) }
                    }
                }
                if let pump {
                    continuation.resume(returning: pump)
                } else if let startError {
                    continuation.resume(throwing: startError)
                } else {
                    continuation.resume(throwing: NolaError.llm(.invalidResponse(reason: "Failed to start Core agent turn pump")))
                }
            }
        }
        return try await withActivePump(pump) {
            try Task.checkCancellation()
            await onPumpCreated(pump)
            var journalOwner: IOSAssistantJournalIdentity?
            while true {
                let action = try await consumeEvents(
                    pump: pump, conversationID: conversationID, runID: runID, assistantMessageID: assistantMessageID,
                    queuedMessageID: queuedMessageID, hostExecutor: hostExecutor, callbacks: callbacks,
                    journalOwner: &journalOwner
                )
                switch action {
                case .finished(let result): return result
                case .source(let requestID, let tool, let arguments):
                    await respondToSource(pump, requestID: requestID, tool: tool, arguments: arguments,
                                          sources: sources, owner: conversationID, runtime: runtime)
                case .localModel(let requestID, let systemPrompt, let prompt, let stream):
                    await handleLocalModelRequest(pump: pump, requestId: requestID, systemPrompt: systemPrompt,
                                                  prompt: prompt, stream: stream, localModelClient: localModelClient)
                }
            }
        }
    }

    private enum PumpAction: Sendable {
        case finished(IOSCoreAgentTurnResult)
        case source(String, IOSDataSourceTools.Tool, AgentCoreJSONValue?)
        case localModel(requestID: String, systemPrompt: String, prompt: String, stream: Bool)
    }

    @MainActor
    private static func respondToSource(
        _ pump: AppleCoreAgentTurnPump, requestID: String, tool: IOSDataSourceTools.Tool, arguments: AgentCoreJSONValue?,
        sources: IOSDataSourceTools, owner: String, runtime: IOSApplicationRuntime
    ) async {
        var reply = IOSDataSourceTools.unavailable
        if let arguments, let raw = try? arguments.foundationValue() {
            reply = await sources.respond(tool, owner: owner, runtime: runtime, arguments: raw)
        }
        reply["request_id"] = requestID
        _ = pump.respond(reply)
    }

    // After the first metadata admission, presentation must never hold up the
    // Core reader. Each cursor points to a complete, verified prefix of ONE
    // journal. Coalesce only those wakeups, never model text or control events.
    private struct JournalUpdates: Sendable {
        let feed: AsyncStream<IOSAssistantJournalCursor>.Continuation
        let delivery: Task<Void, Never>

        init(_ publish: @escaping @MainActor @Sendable (IOSAssistantJournalCursor) async -> Bool) {
            let (stream, feed) = AsyncStream.makeStream(of: IOSAssistantJournalCursor.self, bufferingPolicy: .bufferingNewest(1))
            self.feed = feed
            delivery = Task { @MainActor in
                for await cursor in stream {
                    guard !Task.isCancelled else { return }
                    _ = await publish(cursor)
                }
            }
        }

        func finish() async {
            feed.finish()
            await withTaskCancellationHandler { await delivery.value } onCancel: { delivery.cancel() }
        }
    }

    // Keep polling and event decoding on the concurrent executor in the same
    // cancellable task. A device source or local model gets one typed request
    // at a time and must respond before this consumer resumes.
    @concurrent
    private static func consumeEvents(
        pump: AppleCoreAgentTurnPump, conversationID: String, runID: String, assistantMessageID: String,
        queuedMessageID: String?, hostExecutor: IOSAgentHostExecutor, callbacks: IOSCoreAgentTurnCallbacks,
        journalOwner: inout IOSAssistantJournalIdentity?
    ) async throws -> PumpAction {
        var updates: JournalUpdates?
        defer { updates?.feed.finish(); updates?.delivery.cancel() }
        while true {
            if Task.isCancelled { pump.cancel(); throw CancellationError() }
            guard let event = await Self.pollNextEvent(pump: pump, journalOwnsText: journalOwner != nil),
                  let kind = event["kind"] as? String, kind != "idle" else { continue }
            if kind != "journal_committed", let pending = updates {
                // Flush before resets, interactions and terminal events so that
                // a late UI notification cannot overtake a control boundary.
                await pending.finish()
                updates = nil
                try Task.checkCancellation()
            }
            switch kind {
            case "eof":
                try Task.checkCancellation()
                throw NolaError.llm(.invalidResponse(reason: String(localized: "Incomplete")))
            case "user_message_committed": await callbacks.onUserMessageCommitted()
            case "text_delta":
                if journalOwner == nil, let delta = event["delta"] as? String, !delta.isEmpty { await callbacks.onTextDelta(delta) }
            case "reasoning_delta":
                if journalOwner == nil, let delta = event["delta"] as? String, !delta.isEmpty { await callbacks.onReasoningDelta(delta) }
            case "stream_reset": await callbacks.onStreamReset()
            case "model_retry":
                if let message = event["message"] as? String, !message.isEmpty { await callbacks.onModelRetry(message) }
            case "tool_started":
                guard let callID = event["call_id"] as? String, !callID.isEmpty else { continue }
                let toolName = event["name"] as? String ?? "tool"
                Logger.shared.log(.debug, "CoreTurn", "Tool started", metadata: ["tool": toolName, "conversationId": conversationID])
                let arguments = AppleV2StreamEventPayload.toolArguments(in: event) ?? ""
                await callbacks.onToolStarted(callID, toolName, arguments)
            case "tool_finished":
                guard let callID = event["call_id"] as? String, !callID.isEmpty else { continue }
                let toolName = event["name"] as? String ?? "tool"
                let status: HostAgentToolEvent.Status = event["cancelled"] as? Bool == true
                    ? .cancelled : (event["is_error"] as? Bool == true ? .failed : .succeeded)
                Logger.shared.log(status == .failed ? .warn : .debug, "CoreTurn", "Tool finished",
                                  metadata: ["tool": toolName, "status": status.rawValue, "conversationId": conversationID])
                await callbacks.onToolFinished(callID, toolName, status, event["summary"] as? String ?? "")
            case "journal_committed":
                guard let publish = callbacks.onJournalCursor,
                      let frame = event["frame"] as? [String: Any],
                      frame["type"] as? String == "assistant_journal_committed_v1",
                      let through = frame["through"] as? [String: Any],
                      let data = try? JSONSerialization.data(withJSONObject: through),
                      let cursor = try? JSONDecoder().decode(IOSAssistantJournalCursor.self, from: data),
                      cursor.identity.conversation_id == conversationID, cursor.identity.run_id == runID,
                      cursor.identity.assistant_message_id == assistantMessageID,
                      journalOwner == nil || journalOwner == cursor.identity else {
                    await updates?.finish()
                    updates = nil
                    try Task.checkCancellation()
                    await callbacks.onJournalCommitted()
                    continue
                }
                if journalOwner != nil {
                    if updates == nil { updates = JournalUpdates(publish) }
                    updates?.feed.yield(cursor)
                } else if await publish(cursor) {
                    journalOwner = cursor.identity
                } else {
                    await callbacks.onJournalCommitted()
                }
            case "device_tool_request":
                let reqId = event["request_id"] as? String ?? ""
                let toolName = event["tool_name"] as? String ?? ""
                let argsObj = event["arguments"] ?? [String: Any]()
                if let tool = IOSDataSourceTools.Tool(rawValue: toolName) {
                    guard !reqId.isEmpty,
                          AppleRemoteHostAPI.sameOwner(event["conversation_id"] as? String ?? conversationID, conversationID),
                          (event["run_id"] as? String ?? runID) == runID else {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
                    return .source(reqId, tool, try? AgentCoreJSONValue(foundationValue: argsObj))
                }
                await Self.handleDeviceToolRequest(pump: pump, requestId: reqId, toolName: toolName, rawArguments: argsObj, sessionId: conversationID, hostExecutor: hostExecutor)
            case "local_model_request":
                return .localModel(
                    requestID: event["request_id"] as? String ?? "",
                    systemPrompt: event["system_prompt"] as? String ?? "",
                    prompt: formatLocalModelMessages(event["messages"] as? [[String: Any]] ?? []),
                    stream: event["stream"] as? Bool ?? true
                )
            case "approval_request":
                let reqId = event["request_id"] as? String ?? ""
                let tool = event["tool"] as? String ?? ""
                let reason = event["reason"] as? String ?? ""
                let failure = NSLocalizedString("chat.agent.permission_inactive", comment: "")
                guard !reqId.isEmpty,
                      (event["conversation_id"] as? String ?? conversationID).caseInsensitiveCompare(conversationID) == .orderedSame,
                      (event["run_id"] as? String ?? runID) == runID else { throw NolaError.llm(.invalidResponse(reason: failure)) }
                let expiry = event["expires_at_ms"] as? Int64 ?? Int64(Date().timeIntervalSince1970 * 1000) + 300_000
                let request = IOSAgentPermissionRequest(
                    coreRequestID: reqId, callID: reqId, capabilityID: tool,
                    allowConversation: event["allow_session_grant"] as? Bool ?? false,
                    rationale: reason.isEmpty ? tool : reason, scope: AppleV2StreamEventPayload.toolArguments(in: event),
                    originKind: "core_approval", targetPreview: event["target_preview"] as? String,
                    suggestedPrefix: event["suggested_prefix"] as? String, instructions: [], childOwner: nil
                )
                let decision = await callbacks.onApprovalRequest(request, expiry)
                guard pump.respond(["request_id": reqId, "conversation_id": conversationID, "approved": decision != .deny, "decision": decision.rawValue]) else {
                    try Task.checkCancellation(); throw NolaError.llm(.invalidResponse(reason: failure))
                }
            case "user_question":
                let reqId = event["request_id"] as? String ?? ""
                let answer = await callbacks.onUserQuestion(reqId, event["question"] as? String ?? "", event["options"] as? [String] ?? [])
                _ = pump.respond(answer.map { ["request_id": reqId, "answer": $0] } ?? ["request_id": reqId, "cancelled": true])
            case "turn_completed":
                let flags = AppleV2StreamEventPayload.terminalFlags(event)
                let status = flags.cancelled ? "cancelled" : flags.incomplete ? "incomplete" : "completed"
                let textLen = (event["final_text"] as? String)?.count ?? 0
                Logger.shared.log(.info, "CoreTurn", "Turn settled (status=\(status), chars=\(textLen))", metadata: ["status": status, "count": "\(textLen)", "conversationId": conversationID])
                return .finished(.init(finalText: event["final_text"] as? String ?? "", cancelled: flags.cancelled,
                                       incomplete: flags.incomplete))
            case "turn_failed":
                let canonical = (event["canonical_error"] ?? event["error_detail"]) as? [String: Any]
                if queuedMessageID != nil, canonical?["code"] as? String == IOSStaleQueuedMessage.code {
                    throw IOSStaleQueuedMessage()
                }
                let errMsg = event["error"] as? String ?? "Agent turn failed"
                let cancelled = (event["cancelled"] as? Bool) == true
                Logger.shared.log(cancelled ? .info : .error, "CoreTurn", "Turn failed: \(errMsg)", metadata: ["error": errMsg, "status": cancelled ? "cancelled" : "failed", "conversationId": conversationID])
                if cancelled { throw CancellationError() }
                if errMsg == "workspace_unavailable" { throw IOSApplicationRuntimeError.rejected(errMsg) }
                throw NolaError.llm(.invalidResponse(reason: errMsg))
            default: continue
            }
        }
    }

    private static func handleDeviceToolRequest(
        pump: AppleCoreAgentTurnPump, requestId: String, toolName: String,
        rawArguments: Any, sessionId: String, hostExecutor: IOSAgentHostExecutor
    ) async {
        guard let capability = IOSAgentHostExecutor.installedToolCapabilities[toolName] else {
            _ = pump.respond(["request_id": requestId, "is_error": true, "error_code": "unsupported_device_tool", "output": ["error": "Device tool '\(toolName)' is not installed on iOS"]])
            return
        }
        guard let argsVal = try? AgentCoreJSONValue(foundationValue: rawArguments), case .object = argsVal else {
            _ = pump.respond(["request_id": requestId, "is_error": true, "error_code": "invalid_arguments", "output": ["error": "invalid_arguments"]])
            return
        }
        let result = await hostExecutor.executeBridge(callId: requestId, toolName: toolName, capability: capability, arguments: argsVal, grant: nil, sessionId: sessionId)
        guard let encodedOutput = try? result.output.foundationValue() else {
            _ = pump.respond(["request_id": requestId, "is_error": true, "error_code": "invalid_output", "output": ["error": "invalid_output"]])
            return
        }
        _ = pump.respond(["request_id": requestId, "is_error": result.isError, "output": encodedOutput])
    }

    // The local model's compact transcript is separate from the complete
    // structured input displayed when a user opens a tool call.
    private static func stringifyCompact(_ value: Any?) -> String {
        guard let value, JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value),
              let str = String(data: data, encoding: .utf8) else { return value.map { "\($0)" } ?? "" }
        return String(str.prefix(240))
    }

    private static func formatLocalModelMessages(_ messages: [[String: Any]]) -> String {
        if messages.count == 1, (messages[0]["role"] as? String) == "user", let content = extractMessageContent(messages[0]["content"]) { return content }
        return messages.compactMap { msg -> String? in
            let role = (msg["role"] as? String ?? "user").lowercased()
            let content = extractMessageContent(msg["content"]) ?? ""
            switch role {
            case "system": return content.isEmpty ? nil : "[System]\n\(content)"
            case "user": return content.isEmpty ? nil : "[User]\n\(content)"
            case "assistant":
                var parts = content.isEmpty ? [String]() : [content]
                for call in msg["tool_calls"] as? [[String: Any]] ?? [] {
                    let fn = call["function"] as? [String: Any]
                    let name = call["name"] as? String ?? fn?["name"] as? String ?? "tool"
                    parts.append("<tool_call name=\"\(name)\">\(stringifyCompact(call["arguments"] ?? fn?["arguments"]))</tool_call>")
                }
                return parts.isEmpty ? nil : "[Assistant]\n" + parts.joined(separator: "\n")
            case "tool":
                let toolName = msg["name"] as? String ?? msg["tool_name"] as? String ?? "tool"
                let callId = msg["tool_call_id"] as? String ?? ""
                return "\(callId.isEmpty ? "[Tool Result: \(toolName)]" : "[Tool Result: \(toolName) (\(callId))]")\n\(content)"
            default: return content.isEmpty ? nil : "[\(role.capitalized)]\n\(content)"
            }
        }.joined(separator: "\n\n")
    }

    private static func extractMessageContent(_ raw: Any?) -> String? {
        if let str = raw as? String { return str }
        if let parts = raw as? [[String: Any]] {
            let texts = parts.compactMap { ($0["text"] as? String) ?? ($0["content"] as? String) }
            return texts.isEmpty ? nil : texts.joined(separator: "\n")
        }
        return nil
    }

    private static func handleLocalModelRequest(
        pump: AppleCoreAgentTurnPump, requestId: String, systemPrompt: String, prompt: String,
        stream: Bool, localModelClient: LLMClient?
    ) async {
        guard let localModelClient else {
            _ = pump.respond(["request_id": requestId, "kind": "error", "error": "On-device local model client is unavailable"])
            return
        }
        do {
            let reply: String
            if stream {
                let modelInput = ModelInput(dateRange: .init(start: "", end: ""), candidates: [], userPrefs: ["message": prompt, "custom_system_prompt": systemPrompt])
                var accumulated = ""
                let stream = await localModelClient.generateSummaryStream(input: modelInput)
                for try await chunk in stream {
                    if Task.isCancelled { throw CancellationError() }
                    guard !chunk.isEmpty else { continue }
                    accumulated += chunk
                    _ = pump.respond(["request_id": requestId, "kind": "text_delta", "delta": chunk])
                }
                reply = accumulated
            } else {
                reply = try await localModelClient.chat(message: prompt, systemPrompt: systemPrompt, enableThinking: true, timeout: nil)
            }
            _ = pump.respond(["request_id": requestId, "kind": "completed", "content": reply, "stop_reason": "stop"])
        } catch is CancellationError {
            _ = pump.respond(["request_id": requestId, "kind": "error", "cancelled": true, "error": "cancelled"])
        } catch {
            _ = pump.respond(["request_id": requestId, "kind": "error", "error": error.localizedDescription])
        }
    }

}

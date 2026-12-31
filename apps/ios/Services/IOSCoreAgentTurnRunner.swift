// SPDX-License-Identifier: AGPL-3.0-only
// Thin iOS bridge onto Rust Core's unified `AgentEngine` multi-step turn pump (`nola_core_agent_turn_*`).

import Foundation

nonisolated struct IOSCoreAgentTurnCallbacks: Sendable {
    let onUserMessageCommitted: @MainActor @Sendable () -> Void
    let onTextDelta: @MainActor @Sendable (String) -> Void
    let onReasoningDelta: @MainActor @Sendable (String) -> Void
    let onStreamReset: @MainActor @Sendable () -> Void
    let onModelRetry: @MainActor @Sendable (String) -> Void
    let onToolStarted: @MainActor @Sendable (_ callId: String, _ name: String, _ argsPreview: String) -> Void
    let onToolFinished: @MainActor @Sendable (_ callId: String, _ name: String, _ status: HostAgentToolEvent.Status, _ summary: String) -> Void
    let onJournalCommitted: @MainActor @Sendable () -> Void
    let onApprovalRequest: @MainActor @Sendable (_ request: IOSAgentPermissionRequest, _ expiresAtMs: Int64) async -> AgentCorePermissionDecision
    let onUserQuestion: @MainActor @Sendable (_ requestId: String, _ question: String, _ options: [String]) async -> String?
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
            var route: [String: Any] = [
                "protocol": protocolName, "endpoint": config.baseURL.absoluteString,
                "model": config.model, "max_output_tokens": config.maxCompletionTokens,
                "context_window": preparedModel.parameters.maxContextLength,
                "capabilities": [
                    "toolCalls": config.executionCapabilities.toolCalls, "imageInput": config.executionCapabilities.imageInput,
                    "reasoning": config.executionCapabilities.reasoning, "samplingParameters": config.executionCapabilities.samplingParameters,
                    "streamReasoning": true,
                ],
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

    private static func pollNextEvent(pump: AppleCoreAgentTurnPump, waitMs: UInt32 = 120) async -> [String: Any]? {
        await withCheckedContinuation { cont in
            pollQueue.async { cont.resume(returning: pump.poll(waitMs: waitMs)) }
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

    static func buildMediaPayloads(attachments: [ModelInput.Attachment], userContentJSON: String?) -> [[String: Any]] {
        var result: [[String: Any]] = []
        var seenKeys = Set<String>()
        func appendMedia(base64: String, mimeType: String, filename: String) {
            let trimmedBase64 = base64.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedBase64.isEmpty else { return }
            let resolvedMime = mimeType.trimmingCharacters(in: .whitespacesAndNewlines)
            let finalMime = resolvedMime.isEmpty ? "image/jpeg" : resolvedMime
            let resolvedName = filename.trimmingCharacters(in: .whitespacesAndNewlines)
            let finalName = resolvedName.isEmpty ? "attachment_\(result.count)" : resolvedName
            guard seenKeys.insert("\(finalName)|\(finalMime)|\(trimmedBase64.prefix(64))|\(trimmedBase64.count)").inserted else { return }
            result.append(["bytes_base64": trimmedBase64, "mime_type": finalMime, "filename": finalName])
        }
        for a in attachments { appendMedia(base64: a.base64Data, mimeType: a.mimeType, filename: a.name) }
        if let rawJSON = userContentJSON?.trimmingCharacters(in: .whitespacesAndNewlines), !rawJSON.isEmpty,
           let data = rawJSON.data(using: .utf8),
           let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            for key in ["media", "attachments", "nola.attachments", "attachmentsJSON"] {
                let items: [[String: Any]]? = (root[key] as? [[String: Any]])
                    ?? (root[key] as? String).flatMap { $0.data(using: .utf8) }.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [[String: Any]] }
                guard let items else { continue }
                for (idx, item) in items.enumerated() {
                    appendMedia(
                        base64: (item["bytes_base64"] as? String) ?? (item["base64Data"] as? String) ?? (item["base64"] as? String) ?? (item["data"] as? String) ?? "",
                        mimeType: (item["mime_type"] as? String) ?? (item["mimeType"] as? String) ?? "image/jpeg",
                        filename: (item["filename"] as? String) ?? (item["name"] as? String) ?? "attachment_\(idx)"
                    )
                }
            }
        }
        return result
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
        media: [[String: Any]] = [], documents: [[String: String]] = [], systemBlocks: [[String: Any]] = [],
        route: [String: Any], deviceTools: [[String: Any]],
        healthTool: IOSHealthTool? = nil, dataTools: IOSDataSourceTools? = nil,
        permissionProfile: String? = nil, localModelClient: LLMClient?, hostExecutor: IOSAgentHostExecutor,
        onPumpCreated: @MainActor @Sendable (AppleCoreAgentTurnPump) -> Void,
        callbacks: IOSCoreAgentTurnCallbacks
    ) async throws -> IOSCoreAgentTurnResult {
        var tools = deviceTools.filter { ($0["name"] as? String).flatMap(IOSDataSourceTools.Tool.init(rawValue:)) == nil }
        if let dataTools { tools += try await dataTools.schemas(owner: conversationID, runtime: runtime) }
        if let schema = try await healthTool?.schema(owner: conversationID, runtime: runtime) { tools.append(schema) }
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
        if !documents.isEmpty { req["attachments"] = documents }
        if !media.isEmpty { req["media"] = media }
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
            while true {
                if Task.isCancelled { pump.cancel(); throw CancellationError() }
                guard let event = await Self.pollNextEvent(pump: pump, waitMs: 120),
                      let kind = event["kind"] as? String else { continue }
                switch kind {
                case "idle": continue
                case "eof":
                    try Task.checkCancellation()
                    throw NolaError.llm(.invalidResponse(reason: String(localized: "Incomplete")))
                case "user_message_committed": await callbacks.onUserMessageCommitted()
                case "text_delta":
                    if let delta = event["delta"] as? String, !delta.isEmpty { await callbacks.onTextDelta(delta) }
                case "reasoning_delta":
                    if let delta = event["delta"] as? String, !delta.isEmpty { await callbacks.onReasoningDelta(delta) }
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
                case "journal_committed": await callbacks.onJournalCommitted()
                case "device_tool_request":
                    let reqId = event["request_id"] as? String ?? ""
                    let toolName = event["tool_name"] as? String ?? ""
                    let argsObj = event["arguments"] ?? [String: Any]()
                    if let tool = IOSDataSourceTools.Tool(rawValue: toolName) {
                        var reply: [String: Any]
                        if let dataTools {
                            reply = await dataTools.respond(tool, owner: conversationID, runtime: runtime, arguments: argsObj)
                        } else {
                            reply = ["is_error": true, "error_code": "source_unavailable", "error": String(localized: "data_sources.inline.unavailable.title")]
                        }
                        reply["request_id"] = reqId; _ = pump.respond(reply); continue
                    }
                    if toolName == IOSHealthTool.name, let healthTool {
                        var reply = await healthTool.respond(owner: conversationID, runtime: runtime, arguments: argsObj)
                        reply["request_id"] = reqId; _ = pump.respond(reply); continue
                    }
                    await Self.handleDeviceToolRequest(pump: pump, requestId: reqId, toolName: toolName, rawArguments: argsObj, sessionId: conversationID, hostExecutor: hostExecutor)
                case "local_model_request":
                    await Self.handleLocalModelRequest(pump: pump, requestId: event["request_id"] as? String ?? "", event: event, localModelClient: localModelClient)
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
                    return IOSCoreAgentTurnResult(finalText: event["final_text"] as? String ?? "", cancelled: flags.cancelled,
                                                  incomplete: flags.incomplete)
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

    private static func handleLocalModelRequest(pump: AppleCoreAgentTurnPump, requestId: String, event: [String: Any], localModelClient: LLMClient?) async {
        guard let localModelClient else {
            _ = pump.respond(["request_id": requestId, "kind": "error", "error": "On-device local model client is unavailable"])
            return
        }
        let systemPrompt = event["system_prompt"] as? String ?? ""
        let prompt = formatLocalModelMessages(event["messages"] as? [[String: Any]] ?? [])
        do {
            let reply: String
            if (event["stream"] as? Bool) ?? true {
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

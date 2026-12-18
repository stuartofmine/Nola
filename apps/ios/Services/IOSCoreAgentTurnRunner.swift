// SPDX-License-Identifier: Apache-2.0
// Thin iOS bridge onto Rust Core's unified `AgentEngine` multi-step turn pump (`nola_core_agent_turn_*`).
//
// All remote LLM protocols (OpenAI Chat/Responses, Anthropic, Gemini, SiWC), inline tool-call
// and thinking-tag parsing, multi-step tool loops, web_search/web_fetch, memory/skill tools,
// compaction, policy, and SQLite journal persistence execute natively inside Rust Core.
// iOS stays a thin host servicing only OS-native device tools, on-device MLX callbacks,
// and native approval / user-question sheets.

import Foundation

nonisolated struct IOSCoreAgentTurnCallbacks: Sendable {
    let onUserMessageCommitted: @MainActor @Sendable () -> Void
    let onTextDelta: @MainActor @Sendable (String) -> Void
    let onReasoningDelta: @MainActor @Sendable (String) -> Void
    let onStreamReset: @MainActor @Sendable () -> Void
    let onToolStarted: @MainActor @Sendable (_ callId: String, _ name: String, _ argsPreview: String) -> Void
    let onToolFinished: @MainActor @Sendable (_ callId: String, _ name: String, _ isError: Bool, _ summary: String) -> Void
    let onJournalCommitted: @MainActor @Sendable () -> Void
    let onApprovalRequest: @MainActor @Sendable (_ request: IOSAgentPermissionRequest, _ expiresAtMs: Int64) async -> AgentCorePermissionDecision
    let onUserQuestion: @MainActor @Sendable (_ requestId: String, _ question: String, _ options: [String]) async -> String?
}

nonisolated struct IOSCoreAgentTurnResult: Sendable {
    let finalText: String
    let cancelled: Bool
}

nonisolated enum IOSCoreAgentTurnRunner {
    /// Tools that run 100% natively inside Rust Core (never proxied through Swift).
    private static let rustNativeTools: Set<String> = [
        "web_search",
        "web_fetch",
        "memory_search",
        "memory_store",
        "memory_delete",
        "skill_invoke",
    ]

    /// Build the Rust Core `route` dictionary from a prepared iOS run model.
    @MainActor
    static func buildRoutePayload(
        preparedModel: IOSPreparedRunModel,
        enableThinking: Bool
    ) -> [String: Any] {
        switch preparedModel.executionSource {
        case .http(let config, _):
            let protocolName: String = switch config.wireProtocol {
            case .chatCompletions: "openai_chat"
            case .responses: "openai_responses"
            case .anthropic: "anthropic"
            case .gemini: "gemini"
            }
            var route: [String: Any] = [
                "protocol": protocolName,
                "endpoint": config.baseURL.absoluteString,
                "api_key": config.apiKey,
                "model": config.model,
                "max_output_tokens": config.maxCompletionTokens,
                "context_window": preparedModel.parameters.maxContextLength,
                "capabilities": [
                    "toolCalls": config.executionCapabilities.toolCalls,
                    "imageInput": config.executionCapabilities.imageInput,
                    "reasoning": config.executionCapabilities.reasoning,
                    "samplingParameters": config.executionCapabilities.samplingParameters,
                    "streamReasoning": true,
                ],
            ]
            if config.executionCapabilities.samplingParameters {
                route["temperature"] = config.temperature
                route["top_p"] = config.topP
            }
            if enableThinking, config.executionCapabilities.reasoning {
                if let sel = config.reasoningSelection,
                   case .object(let fields) = sel,
                   case .string(let val) = fields["value"],
                   !val.isEmpty {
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
                "mode": "local_host",
                "model": logicalModelID,
                "context_window": preparedModel.parameters.maxContextLength,
                "max_output_tokens": preparedModel.parameters.maxOutputTokens,
            ]
        }
    }

    /// Cached OS-native iOS device tool schemas (computed once per process).
    @MainActor
    private static var cachedDeviceToolSchemas: [[String: Any]]?

    /// Convert OS-native iOS device tools (excluding tools that run natively in Rust Core)
    /// into Core `device_tools` schema entries.
    @MainActor
    static func buildDeviceToolSchemas() -> [[String: Any]] {
        if let cached = cachedDeviceToolSchemas {
            return cached
        }
        let encoder = JSONEncoder()
        var out: [[String: Any]] = []
        for rawTool in AgentCoreToolCatalog.deviceTools {
            guard let data = try? encoder.encode(rawTool),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let name = obj["name"] as? String,
                  !name.isEmpty,
                  !rustNativeTools.contains(name),
                  IOSAgentHostExecutor.installedToolCapabilities[name] != nil else {
                continue
            }
            let description = obj["description"] as? String ?? ""
            let parameters = obj["parameters"] ?? obj["input_schema"] ?? ["type": "object", "properties": [:]]
            let effect = obj["effect"] as? String ?? "read"
            let cap = obj["capability"] as? String ?? ""
            let domain: String = switch cap {
            case "files_read": "files_read"
            case "files_write": "files_write"
            case "network": "network"
            default: effect == "read" ? "system" : "process"
            }
            out.append([
                "name": name,
                "description": description,
                "parameters": parameters,
                "read_only": effect == "read",
                "domain": domain,
                "tier": "core",
            ])
        }
        cachedDeviceToolSchemas = out
        return out
    }

    /// Poll on a dedicated default-QoS GCD queue so we never block the Swift Concurrency
    /// cooperative thread pool and never trigger QoS priority inversion against Rust's worker thread.
    private static let pollQueue = DispatchQueue(
        label: "com.nola.core-agent-turn.poll",
        qos: .default,
        attributes: .concurrent
    )

    private static func pollNextEvent(pump: AppleCoreAgentTurnPump, waitMs: UInt32 = 120) async -> [String: Any]? {
        await withCheckedContinuation { cont in
            pollQueue.async {
                let ev = pump.poll(waitMs: waitMs)
                cont.resume(returning: ev)
            }
        }
    }
    /// Build Rust Core `media` attachment payloads from explicit `ModelInput.Attachment` items
    /// and any attachment entries embedded inside `userContentJSON`.
    static func buildMediaPayloads(
        attachments: [ModelInput.Attachment],
        userContentJSON: String?
    ) -> [[String: Any]] {
        var result: [[String: Any]] = []
        var seenKeys = Set<String>()

        func appendMedia(base64: String, mimeType: String, filename: String) {
            let trimmedBase64 = base64.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedBase64.isEmpty else { return }
            let trimmedMime = mimeType.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedMime = trimmedMime.isEmpty ? "image/jpeg" : trimmedMime
            let trimmedName = filename.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedName = trimmedName.isEmpty ? "attachment_\(result.count)" : trimmedName
            let dedupeKey = "\(resolvedName)|\(resolvedMime)|\(trimmedBase64.prefix(64))|\(trimmedBase64.count)"
            guard seenKeys.insert(dedupeKey).inserted else { return }
            result.append([
                "bytes_base64": trimmedBase64,
                "mime_type": resolvedMime,
                "filename": resolvedName,
            ])
        }

        for attachment in attachments {
            appendMedia(
                base64: attachment.base64Data,
                mimeType: attachment.mimeType,
                filename: attachment.name
            )
        }

        if let rawJSON = userContentJSON?.trimmingCharacters(in: .whitespacesAndNewlines),
           !rawJSON.isEmpty,
           let data = rawJSON.data(using: .utf8),
           let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            let candidateKeys = ["media", "attachments", "nola.attachments", "attachmentsJSON"]
            for key in candidateKeys {
                let items: [[String: Any]]?
                if let array = root[key] as? [[String: Any]] {
                    items = array
                } else if let jsonString = root[key] as? String,
                          let nestedData = jsonString.data(using: .utf8),
                          let nestedArray = try? JSONSerialization.jsonObject(with: nestedData) as? [[String: Any]] {
                    items = nestedArray
                } else {
                    items = nil
                }
                guard let items else { continue }
                for (idx, item) in items.enumerated() {
                    let b64 = (item["bytes_base64"] as? String)
                        ?? (item["base64Data"] as? String)
                        ?? (item["base64"] as? String)
                        ?? (item["data"] as? String)
                        ?? ""
                    let mime = (item["mime_type"] as? String)
                        ?? (item["mimeType"] as? String)
                        ?? "image/jpeg"
                    let name = (item["filename"] as? String)
                        ?? (item["name"] as? String)
                        ?? "attachment_\(idx)"
                    appendMedia(base64: b64, mimeType: mime, filename: name)
                }
            }
        }

        return result
    }

    /// Convert `AgentCoreContextComponent` entries into Rust Core `system_blocks` payloads.
    static func buildSystemBlocks(from contextComponents: [AgentCoreContextComponent]) -> [[String: Any]] {
        let encoder = JSONEncoder()
        var blocks: [[String: Any]] = []
        blocks.reserveCapacity(contextComponents.count)
        for (idx, component) in contextComponents.enumerated() {
            let text: String
            switch component.content {
            case .string(let raw):
                text = raw
            default:
                guard let encoded = try? encoder.encode(component.content),
                      let string = String(data: encoded, encoding: .utf8) else {
                    continue
                }
                text = string
            }
            guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                continue
            }
            let trimmedID = component.id.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedID = trimmedID.isEmpty ? "context_\(component.kind.rawValue)_\(idx)" : trimmedID
            blocks.append([
                "id": resolvedID,
                "text": text,
            ])
        }
        return blocks
    }

    static func run(
        runtime: IOSApplicationRuntime,
        conversationID: String,
        runID: String,
        userMessageID: String,
        assistantMessageID: String,
        prompt: String,
        userContentJSON: String? = nil,
        systemPrompt: String,
        media: [[String: Any]] = [],
        documents: [[String: String]] = [],
        systemBlocks: [[String: Any]] = [],
        route: [String: Any],
        deviceTools: [[String: Any]],
        healthTool: IOSHealthTool? = nil,
        dataTools: IOSDataSourceTools? = nil,
        permissionProfile: String,
        localModelClient: LLMClient?,
        hostExecutor: IOSAgentHostExecutor,
        onPumpCreated: @MainActor @Sendable (AppleCoreAgentTurnPump) -> Void,
        callbacks: IOSCoreAgentTurnCallbacks
    ) async throws -> IOSCoreAgentTurnResult {
        // Health availability is per conversation and must never enter the process-wide schema cache.
        // The static calendar reader must never bypass conversation source selection.
        var tools = deviceTools.filter { ($0["name"] as? String).flatMap(IOSDataSourceTools.Tool.init(rawValue:)) == nil }
        if let dataTools {
            tools += try await dataTools.schemas(owner: conversationID, runtime: runtime)
        }
        if let schema = try await healthTool?.schema(owner: conversationID, runtime: runtime) {
            tools.append(schema)
        }
        var req: [String: Any] = [
            "conversation_id": conversationID,
            "run_id": runID,
            "user_message_id": userMessageID,
            "assistant_message_id": assistantMessageID,
            "prompt": prompt,
            "resume": true,
            "mobile_safe_builtins": true,
            "publish_live_journal": true,
            "persist_user_message": true,
            "permission_profile": permissionProfile,
            "stream": true,
            "route": route,
            "device_tools": tools,
        ]
        if let userContentJSON { req["user_content_json"] = userContentJSON }
        if !systemPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            req["system_prompt"] = systemPrompt
        }
        if !documents.isEmpty { req["attachments"] = documents }
        if !media.isEmpty {
            req["media"] = media
        }
        if !systemBlocks.isEmpty {
            req["system_blocks"] = systemBlocks
        }

        guard let pump: AppleCoreAgentTurnPump = runtime.withIntelligenceHandle({ appHandle in
            AppleCoreAgentTurnPump(application: appHandle, request: req)
        }) else {
            throw NolaError.llm(.invalidResponse(reason: "Failed to start Core agent turn pump"))
        }

        await onPumpCreated(pump)
        defer { pump.close() }

        return try await withTaskCancellationHandler {
            while true {
                if Task.isCancelled {
                    pump.cancel()
                    throw CancellationError()
                }
                let event = await Self.pollNextEvent(pump: pump, waitMs: 120)
                guard let event, let kind = event["kind"] as? String else {
                    continue
                }
                switch kind {
                case "idle":
                    continue
                case "eof":
                    return IOSCoreAgentTurnResult(finalText: "", cancelled: Task.isCancelled)
                case "user_message_committed":
                    await callbacks.onUserMessageCommitted()
                case "text_delta":
                    if let delta = event["delta"] as? String, !delta.isEmpty {
                        await callbacks.onTextDelta(delta)
                    }
                case "reasoning_delta":
                    if let delta = event["delta"] as? String, !delta.isEmpty {
                        await callbacks.onReasoningDelta(delta)
                    }
                case "stream_reset":
                    await callbacks.onStreamReset()
                case "tool_started":
                    let callId = event["call_id"] as? String ?? UUID().uuidString
                    let name = event["name"] as? String ?? "tool"
                    let argsPreview = Self.stringifyCompact(event["arguments"])
                    await callbacks.onToolStarted(callId, name, argsPreview)
                case "tool_finished":
                    let callId = event["call_id"] as? String ?? ""
                    let name = event["name"] as? String ?? "tool"
                    let isError = (event["is_error"] as? Bool) ?? false
                    let summary = event["summary"] as? String ?? ""
                    await callbacks.onToolFinished(callId, name, isError, summary)
                case "journal_committed":
                    await callbacks.onJournalCommitted()
                case "device_tool_request":
                    let reqId = event["request_id"] as? String ?? ""
                    let toolName = event["tool_name"] as? String ?? ""
                    let argsObj = event["arguments"] ?? [String: Any]()
                    if let tool = IOSDataSourceTools.Tool(rawValue: toolName) {
                        var reply = await dataTools?.respond(tool, owner: conversationID, runtime: runtime, arguments: argsObj)
                            ?? ["is_error": true, "error_code": "source_unavailable", "error": String(localized: "data_sources.inline.unavailable.title")]
                        reply["request_id"] = reqId
                        _ = pump.respond(reply)
                        continue
                    }
                    if toolName == IOSHealthTool.name, let healthTool {
                        var reply = await healthTool.respond(owner: conversationID, runtime: runtime, arguments: argsObj)
                        reply["request_id"] = reqId
                        _ = pump.respond(reply)
                        continue
                    }
                    await Self.handleDeviceToolRequest(
                        pump: pump,
                        requestId: reqId,
                        toolName: toolName,
                        rawArguments: argsObj,
                        sessionId: conversationID,
                        hostExecutor: hostExecutor
                    )
                case "local_model_request":
                    let reqId = event["request_id"] as? String ?? ""
                    await Self.handleLocalModelRequest(
                        pump: pump,
                        requestId: reqId,
                        event: event,
                        localModelClient: localModelClient
                    )
                case "approval_request":
                    let reqId = event["request_id"] as? String ?? ""
                    let tool = event["tool"] as? String ?? ""
                    let reason = event["reason"] as? String ?? ""
                    let argsJSON = Self.stringifyCompact(event["arguments"])
                    let failure = NSLocalizedString("chat.agent.permission_inactive", comment: "")
                    guard !reqId.isEmpty, (event["conversation_id"] as? String ?? conversationID) == conversationID,
                          (event["run_id"] as? String ?? runID) == runID else {
                        throw NolaError.llm(.invalidResponse(reason: failure))
                    }
                    let expiry = event["expires_at_ms"] as? Int64 ?? Int64(Date().timeIntervalSince1970 * 1000) + 300_000
                    let request = IOSAgentPermissionRequest(
                        coreRequestID: reqId, callID: reqId, capabilityID: tool,
                        allowConversation: event["allow_session_grant"] as? Bool ?? false,
                        rationale: reason.isEmpty ? tool : reason, scope: argsJSON,
                        originKind: "core_approval", targetPreview: event["target_preview"] as? String,
                        instructions: [], childOwner: nil
                    )
                    let decision = await callbacks.onApprovalRequest(request, expiry)
                    guard pump.respond([
                        "request_id": reqId, "conversation_id": conversationID,
                        "approved": decision != .deny, "decision": decision.rawValue,
                    ]) else {
                        try Task.checkCancellation()
                        throw NolaError.llm(.invalidResponse(reason: failure))
                    }
                case "user_question":
                    let reqId = event["request_id"] as? String ?? ""
                    let question = event["question"] as? String ?? ""
                    let options = event["options"] as? [String] ?? []
                    let answer = await callbacks.onUserQuestion(reqId, question, options)
                    if let answer {
                        _ = pump.respond([
                            "request_id": reqId,
                            "answer": answer,
                        ])
                    } else {
                        _ = pump.respond([
                            "request_id": reqId,
                            "cancelled": true,
                        ])
                    }
                case "turn_completed":
                    let finalText = event["final_text"] as? String ?? ""
                    let cancelled = (event["cancelled"] as? Bool) ?? false
                    return IOSCoreAgentTurnResult(finalText: finalText, cancelled: cancelled)
                case "turn_failed":
                    let cancelled = (event["cancelled"] as? Bool) ?? false
                    if cancelled {
                        throw CancellationError()
                    }
                    let errMsg = event["error"] as? String ?? "Agent turn failed"
                    throw NolaError.llm(.invalidResponse(reason: errMsg))
                default:
                    continue
                }
            }
        } onCancel: {
            pump.cancel()
        }
    }

    private static func handleDeviceToolRequest(
        pump: AppleCoreAgentTurnPump,
        requestId: String,
        toolName: String,
        rawArguments: Any,
        sessionId: String,
        hostExecutor: IOSAgentHostExecutor
    ) async {
        guard let capability = IOSAgentHostExecutor.installedToolCapabilities[toolName] else {
            _ = pump.respond([
                "request_id": requestId,
                "is_error": true,
                "error_code": "unsupported_device_tool",
                "output": ["error": "Device tool '\(toolName)' is not installed on iOS"],
            ])
            return
        }
        guard let argsVal = try? AgentCoreJSONValue(foundationValue: rawArguments),
              case .object = argsVal else {
            _ = pump.respond(["request_id": requestId, "is_error": true,
                              "error_code": "invalid_arguments", "output": ["error": "invalid_arguments"]])
            return
        }
        let result = await hostExecutor.executeBridge(
            callId: requestId,
            toolName: toolName,
            capability: capability,
            arguments: argsVal,
            grant: nil,
            sessionId: sessionId
        )
        guard let encodedOutput = try? result.output.foundationValue() else {
            _ = pump.respond(["request_id": requestId, "is_error": true,
                              "error_code": "invalid_output", "output": ["error": "invalid_output"]])
            return
        }
        _ = pump.respond([
            "request_id": requestId,
            "is_error": result.isError,
            "output": encodedOutput,
        ])
    }

    private static func formatLocalModelMessages(_ messages: [[String: Any]]) -> String {
        if messages.count == 1,
           let role = messages[0]["role"] as? String,
           role == "user",
           let content = extractMessageContent(messages[0]["content"]) {
            return content
        }
        var sections: [String] = []
        sections.reserveCapacity(messages.count)
        for msg in messages {
            let role = (msg["role"] as? String ?? "user").lowercased()
            let content = extractMessageContent(msg["content"]) ?? ""
            switch role {
            case "system":
                if !content.isEmpty {
                    sections.append("[System]\n\(content)")
                }
            case "user":
                if !content.isEmpty {
                    sections.append("[User]\n\(content)")
                }
            case "assistant":
                var parts: [String] = []
                if !content.isEmpty {
                    parts.append(content)
                }
                if let toolCalls = msg["tool_calls"] as? [[String: Any]], !toolCalls.isEmpty {
                    for call in toolCalls {
                        let name = call["name"] as? String
                            ?? (call["function"] as? [String: Any])?["name"] as? String
                            ?? "tool"
                        let args = call["arguments"]
                            ?? (call["function"] as? [String: Any])?["arguments"]
                        let argsStr = stringifyCompact(args)
                        parts.append("<tool_call name=\"\(name)\">\(argsStr)</tool_call>")
                    }
                }
                if !parts.isEmpty {
                    sections.append("[Assistant]\n" + parts.joined(separator: "\n"))
                }
            case "tool":
                let toolName = msg["name"] as? String ?? msg["tool_name"] as? String ?? "tool"
                let callId = msg["tool_call_id"] as? String ?? ""
                let header = callId.isEmpty ? "[Tool Result: \(toolName)]" : "[Tool Result: \(toolName) (\(callId))]"
                sections.append("\(header)\n\(content)")
            default:
                if !content.isEmpty {
                    sections.append("[\(role.capitalized)]\n\(content)")
                }
            }
        }
        return sections.joined(separator: "\n\n")
    }

    private static func extractMessageContent(_ raw: Any?) -> String? {
        if let str = raw as? String {
            return str
        }
        if let parts = raw as? [[String: Any]] {
            let texts = parts.compactMap { part -> String? in
                if let text = part["text"] as? String { return text }
                if let content = part["content"] as? String { return content }
                return nil
            }
            return texts.isEmpty ? nil : texts.joined(separator: "\n")
        }
        return nil
    }

    private static func handleLocalModelRequest(
        pump: AppleCoreAgentTurnPump,
        requestId: String,
        event: [String: Any],
        localModelClient: LLMClient?
    ) async {
        guard let localModelClient else {
            _ = pump.respond([
                "request_id": requestId,
                "kind": "error",
                "error": "On-device local model client is unavailable",
            ])
            return
        }
        let systemPrompt = event["system_prompt"] as? String ?? ""
        let messages = event["messages"] as? [[String: Any]] ?? []
        let shouldStream = (event["stream"] as? Bool) ?? true
        let prompt = formatLocalModelMessages(messages)
        do {
            let reply: String
            if shouldStream {
                let modelInput = ModelInput(
                    dateRange: ModelInput.DateRange(start: "", end: ""),
                    candidates: [],
                    userPrefs: [
                        "message": prompt,
                        "custom_system_prompt": systemPrompt,
                    ]
                )
                var accumulated = ""
                let stream = localModelClient.generateSummaryStream(input: modelInput)
                for try await chunk in stream {
                    if Task.isCancelled {
                        throw CancellationError()
                    }
                    guard !chunk.isEmpty else { continue }
                    accumulated += chunk
                    _ = pump.respond([
                        "request_id": requestId,
                        "kind": "text_delta",
                        "delta": chunk,
                    ])
                }
                reply = accumulated
            } else {
                reply = try await localModelClient.chat(
                    message: prompt,
                    systemPrompt: systemPrompt,
                    enableThinking: true,
                    timeout: nil
                )
            }
            _ = pump.respond([
                "request_id": requestId,
                "kind": "completed",
                "content": reply,
                "stop_reason": "stop",
            ])
        } catch is CancellationError {
            _ = pump.respond([
                "request_id": requestId,
                "kind": "error",
                "cancelled": true,
                "error": "cancelled",
            ])
        } catch {
            _ = pump.respond([
                "request_id": requestId,
                "kind": "error",
                "error": error.localizedDescription,
            ])
        }
    }

    private static func stringifyCompact(_ value: Any?) -> String {
        guard let value,
              JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value),
              let str = String(data: data, encoding: .utf8) else {
            return value.map { "\($0)" } ?? ""
        }
        return String(str.prefix(240))
    }
}

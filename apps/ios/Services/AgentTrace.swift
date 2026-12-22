// SPDX-License-Identifier: Apache-2.0
import Foundation

nonisolated public let agentTraceSchemaVersion = 1

nonisolated public enum AgentTraceKind: String, Codable, Sendable, Equatable {
    case runStarted = "run.started", promptComposed = "prompt.composed", phaseChanged = "phase.changed"
    case toolStarted = "tool.started", toolProgress = "tool.progress"
    case toolPermissionRequested = "tool.permission.requested", toolPermissionResolved = "tool.permission.resolved"
    case toolCompleted = "tool.completed", hookStarted = "hook.started", hookCompleted = "hook.completed"
    case planUpdated = "plan.updated", subagentUpdated = "subagent.updated", usageSnapshot = "usage.snapshot"
    case memoryUsed = "memory.used", validationUpdated = "validation.updated", contextCompacted = "context.compacted"
    case runCompleted = "run.completed", runFailed = "run.failed", runCancelled = "run.cancelled"
}

nonisolated public enum AgentTraceStatus: String, Codable, Sendable, Equatable {
    case pending, running, waiting, succeeded, failed, cancelled, incomplete
}

nonisolated public enum AgentTraceVisibility: String, Codable, Sendable, Equatable {
    case summary, detail, `internal`
}

nonisolated public enum AgentTraceResourceOperation: String, Codable, Sendable, Equatable {
    case unknown, read, create, update, delete, execute, open, search
}

nonisolated public struct AgentTraceResource: Codable, Sendable, Equatable {
    public var uri: String
    public var operation: AgentTraceResourceOperation
    public var displayName, mimeType: String?

    public init(uri: String, operation: AgentTraceResourceOperation, displayName: String? = nil, mimeType: String? = nil) {
        self.uri = uri; self.operation = operation; self.displayName = displayName; self.mimeType = mimeType
    }

    enum CodingKeys: String, CodingKey { case uri, operation, displayName = "display_name", mimeType = "mime_type" }
}

nonisolated public struct AgentTraceUsage: Codable, Sendable, Equatable {
    public var usedTokens, contextWindowTokens, promptTokenLimit: Int
    public var cachedInputTokens, cacheWriteInputTokens: Int?
    public var cachedInputTokensReported, cacheWriteInputTokensReported: Bool?

    public init(usedTokens: Int = 0, contextWindowTokens: Int = 0, promptTokenLimit: Int = 0, cachedInputTokens: Int? = nil, cachedInputTokensReported: Bool? = nil, cacheWriteInputTokens: Int? = nil, cacheWriteInputTokensReported: Bool? = nil) {
        self.usedTokens = usedTokens; self.contextWindowTokens = contextWindowTokens; self.promptTokenLimit = promptTokenLimit
        self.cachedInputTokens = cachedInputTokens; self.cachedInputTokensReported = cachedInputTokensReported
        self.cacheWriteInputTokens = cacheWriteInputTokens; self.cacheWriteInputTokensReported = cacheWriteInputTokensReported
    }

    enum CodingKeys: String, CodingKey {
        case usedTokens = "used_tokens", contextWindowTokens = "context_window_tokens", promptTokenLimit = "prompt_token_limit"
        case cachedInputTokens = "cached_input_tokens", cachedInputTokensReported = "cached_input_tokens_reported"
        case cacheWriteInputTokens = "cache_write_input_tokens", cacheWriteInputTokensReported = "cache_write_input_tokens_reported"
    }
}

nonisolated public struct AgentTraceValidation: Codable, Sendable, Equatable {
    public var status: String
    public var level, summary, nextAction: String?

    public init(status: String, level: String? = nil, summary: String? = nil, nextAction: String? = nil) {
        self.status = status; self.level = level; self.summary = summary; self.nextAction = nextAction
    }

    enum CodingKeys: String, CodingKey { case status, level, summary, nextAction = "next_action" }
}

nonisolated public struct AgentTraceMemoryUsage: Codable, Sendable, Equatable {
    public var recordId, componentId: String
    public var scope, namespace: AgentCoreJSONValue?
    public var provenanceKind, source, title, observedAt: String?
    public var requiresCurrentStateVerification, truncated: Bool

    enum CodingKeys: String, CodingKey {
        case scope, namespace, source, title, truncated
        case recordId = "record_id", componentId = "component_id", provenanceKind = "provenance_kind"
        case observedAt = "observed_at", requiresCurrentStateVerification = "requires_current_state_verification"
    }
}

nonisolated public struct AgentTracePayload: Codable, Sendable, Equatable {
    public var phase, summary, detail, toolName, callId, permissionRequestId, permissionScope, permissionDecision, reason, code: String?
    public var arguments, result: AgentCoreJSONValue?
    public var progress: Double?
    public var usage: AgentTraceUsage?
    public var promptCacheDiagnostic: AgentCorePromptCacheDiagnostic?
    public var validation: AgentTraceValidation?
    public var resources: [AgentTraceResource]
    public var memories: [AgentTraceMemoryUsage]

    public init(
        phase: String? = nil, summary: String? = nil, detail: String? = nil, toolName: String? = nil, callId: String? = nil,
        arguments: AgentCoreJSONValue? = nil, result: AgentCoreJSONValue? = nil,
        permissionRequestId: String? = nil, permissionScope: String? = nil, permissionDecision: String? = nil,
        reason: String? = nil, code: String? = nil, progress: Double? = nil, usage: AgentTraceUsage? = nil,
        promptCacheDiagnostic: AgentCorePromptCacheDiagnostic? = nil, validation: AgentTraceValidation? = nil,
        resources: [AgentTraceResource] = [], memories: [AgentTraceMemoryUsage] = []
    ) {
        self.phase = phase; self.summary = summary; self.detail = detail; self.toolName = toolName; self.callId = callId
        self.arguments = arguments; self.result = result; self.permissionRequestId = permissionRequestId
        self.permissionScope = permissionScope; self.permissionDecision = permissionDecision
        self.reason = reason; self.code = code; self.progress = progress; self.usage = usage
        self.promptCacheDiagnostic = promptCacheDiagnostic; self.validation = validation
        self.resources = resources; self.memories = memories
    }

    enum CodingKeys: String, CodingKey {
        case phase, summary, detail, arguments, result, reason, code, progress, usage, validation, resources, memories
        case promptCacheDiagnostic = "prompt_cache_diagnostic", toolName = "tool_name", callId = "call_id"
        case permissionRequestId = "permission_request_id", permissionScope = "permission_scope", permissionDecision = "permission_decision"
    }

    public init(from decoder: Decoder) throws {
        enum RetiredKeys: String, CodingKey { case delta }
        let retired = try decoder.container(keyedBy: RetiredKeys.self)
        guard !retired.contains(.delta) else {
            throw DecodingError.dataCorruptedError(forKey: .delta, in: retired, debugDescription: "Trace payload cannot carry assistant content")
        }
        let c = try decoder.container(keyedBy: CodingKeys.self)
        phase = try c.decodeIfPresent(String.self, forKey: .phase)
        summary = try c.decodeIfPresent(String.self, forKey: .summary)
        detail = try c.decodeIfPresent(String.self, forKey: .detail)
        toolName = try c.decodeIfPresent(String.self, forKey: .toolName)
        callId = try c.decodeIfPresent(String.self, forKey: .callId)
        arguments = try c.decodeIfPresent(AgentCoreJSONValue.self, forKey: .arguments)
        result = try c.decodeIfPresent(AgentCoreJSONValue.self, forKey: .result)
        permissionRequestId = try c.decodeIfPresent(String.self, forKey: .permissionRequestId)
        permissionScope = try c.decodeIfPresent(String.self, forKey: .permissionScope)
        permissionDecision = try c.decodeIfPresent(String.self, forKey: .permissionDecision)
        reason = try c.decodeIfPresent(String.self, forKey: .reason)
        code = try c.decodeIfPresent(String.self, forKey: .code)
        progress = try c.decodeIfPresent(Double.self, forKey: .progress)
        usage = try c.decodeIfPresent(AgentTraceUsage.self, forKey: .usage)
        promptCacheDiagnostic = try c.decodeIfPresent(AgentCorePromptCacheDiagnostic.self, forKey: .promptCacheDiagnostic)
        validation = try c.decodeIfPresent(AgentTraceValidation.self, forKey: .validation)
        resources = try c.decodeIfPresent([AgentTraceResource].self, forKey: .resources) ?? []
        memories = try c.decodeIfPresent([AgentTraceMemoryUsage].self, forKey: .memories) ?? []
    }
}

nonisolated public struct AgentTraceEvent: Codable, Sendable, Equatable, Identifiable {
    public var schemaVersion: Int
    public var traceId, runId, conversationId, turnId, eventId, emittedAt: String
    public var messageId, spanId, parentSpanId: String?
    public var sequence: UInt64
    public var kind: AgentTraceKind
    public var status: AgentTraceStatus
    public var visibility: AgentTraceVisibility
    public var payload: AgentTracePayload
    public var id: String { eventId }

    public init(
        schemaVersion: Int = agentTraceSchemaVersion, traceId: String, runId: String, conversationId: String,
        messageId: String? = nil, turnId: String, eventId: String = "event_\(UUID().uuidString)", sequence: UInt64,
        emittedAt: String? = nil, kind: AgentTraceKind, spanId: String? = nil,
        parentSpanId: String? = nil, status: AgentTraceStatus = .running, visibility: AgentTraceVisibility = .summary,
        payload: AgentTracePayload = .init()
    ) {
        self.schemaVersion = schemaVersion; self.traceId = traceId; self.runId = runId; self.conversationId = conversationId
        self.messageId = messageId; self.turnId = turnId; self.eventId = eventId; self.sequence = sequence
        self.emittedAt = emittedAt ?? AppleJSONCodec.iso8601String(); self.kind = kind; self.spanId = spanId; self.parentSpanId = parentSpanId
        self.status = status; self.visibility = visibility; self.payload = payload
    }

    enum CodingKeys: String, CodingKey {
        case kind, sequence, status, visibility, payload
        case schemaVersion = "schema_version", traceId = "trace_id", runId = "run_id", conversationId = "conversation_id"
        case messageId = "message_id", turnId = "turn_id", eventId = "event_id", emittedAt = "emitted_at"
        case spanId = "span_id", parentSpanId = "parent_span_id"
    }
}

nonisolated public struct AgentTraceActivity: Sendable, Equatable, Identifiable {
    public var spanId: String
    public var toolName, summary, detail, permissionRequestId: String?
    public var status: AgentTraceStatus
    public var arguments, result: AgentCoreJSONValue?
    public var resources: [AgentTraceResource]
    public var startedSequence: UInt64
    public var finishedSequence: UInt64?
    public var id: String { spanId }

    public init(spanId: String, toolName: String? = nil, status: AgentTraceStatus, summary: String? = nil, detail: String? = nil, arguments: AgentCoreJSONValue? = nil, result: AgentCoreJSONValue? = nil, resources: [AgentTraceResource] = [], permissionRequestId: String? = nil, startedSequence: UInt64, finishedSequence: UInt64? = nil) {
        self.spanId = spanId; self.toolName = toolName; self.status = status; self.summary = summary; self.detail = detail
        self.arguments = arguments; self.result = result; self.resources = resources
        self.permissionRequestId = permissionRequestId; self.startedSequence = startedSequence; self.finishedSequence = finishedSequence
    }
}

nonisolated public struct AgentRunProjection: Sendable, Equatable {
    public var traceId, runId, conversationId, turnId: String
    public var status: AgentTraceStatus
    public var phase, terminalReason: String?
    public var activities: [AgentTraceActivity]
    public var memories: [AgentTraceMemoryUsage]
    public var usage: AgentTraceUsage?
    public var promptCacheDiagnostic: AgentCorePromptCacheDiagnostic?
    public var validation: AgentTraceValidation?
    public var lastSequence: UInt64

    public init(
        traceId: String = "", runId: String = "", conversationId: String = "", turnId: String = "",
        status: AgentTraceStatus = .running, phase: String? = nil, activities: [AgentTraceActivity] = [],
        memories: [AgentTraceMemoryUsage] = [], usage: AgentTraceUsage? = nil,
        promptCacheDiagnostic: AgentCorePromptCacheDiagnostic? = nil, validation: AgentTraceValidation? = nil,
        terminalReason: String? = nil, lastSequence: UInt64 = 0
    ) {
        self.traceId = traceId; self.runId = runId; self.conversationId = conversationId; self.turnId = turnId
        self.status = status; self.phase = phase; self.activities = activities; self.memories = memories
        self.usage = usage; self.promptCacheDiagnostic = promptCacheDiagnostic; self.validation = validation
        self.terminalReason = terminalReason; self.lastSequence = lastSequence
    }

    public var hostToolEvents: [HostAgentToolEvent] {
        activities.map {
            HostAgentToolEvent(
                id: $0.spanId, name: $0.toolName ?? "tool", argsPreview: $0.arguments?.agentTraceDisplayText ?? "",
                status: $0.hostToolStatus, display: $0.summary ?? "", text: $0.result?.agentTraceDisplayText ?? $0.detail ?? ""
            )
        }
    }

    public func isVisuallyEquivalent(to other: AgentRunProjection) -> Bool {
        status == other.status && phase == other.phase && activities == other.activities && memories == other.memories
            && usage == other.usage && validation == other.validation && terminalReason == other.terminalReason
    }

    public var isTerminal: Bool { [.succeeded, .failed, .cancelled, .incomplete].contains(status) }
    public var hasFinishedThinking: Bool { isTerminal }
}

nonisolated public enum AgentTraceApplyResult: Sendable, Equatable {
    case applied, duplicate, gap(expected: UInt64, received: UInt64), outOfOrder(last: UInt64, received: UInt64)
}

nonisolated public struct AgentTraceReducer: Sendable {
    public private(set) var projection = AgentRunProjection()
    private var seenEventIds = Set<String>()
    public init() {}

    @discardableResult
    public mutating func apply(_ event: AgentTraceEvent) -> AgentTraceApplyResult {
        if seenEventIds.contains(event.eventId) { return .duplicate }
        let expected = projection.lastSequence &+ 1
        if event.sequence > expected { return .gap(expected: expected, received: event.sequence) }
        if event.sequence < expected { return .outOfOrder(last: projection.lastSequence, received: event.sequence) }
        seenEventIds.insert(event.eventId)
        projection.lastSequence = event.sequence
        projection.traceId = event.traceId; projection.runId = event.runId
        projection.conversationId = event.conversationId; projection.turnId = event.turnId
        projection.status = event.status
        applyPayload(event)
        return .applied
    }

    private mutating func applyPayload(_ event: AgentTraceEvent) {
        switch event.kind {
        case .promptComposed, .hookStarted, .hookCompleted, .planUpdated, .subagentUpdated: break
        case .toolProgress where event.payload.toolName == nil && event.payload.callId == nil:
            if projection.phase != "compacting" {
                if event.payload.summary == "model_retry" { projection.phase = "model_retry" }
                else if event.payload.summary == "model_attempt_started" { projection.phase = "processing" }
            }
        case .toolStarted, .toolProgress, .toolPermissionRequested, .toolPermissionResolved, .toolCompleted:
            applyActivity(event)
        case .usageSnapshot:
            projection.usage = event.payload.usage
            projection.promptCacheDiagnostic = event.payload.promptCacheDiagnostic
        case .memoryUsed: projection.memories = event.payload.memories
        case .contextCompacted:
            if let usage = event.payload.usage { projection.usage = usage }
            projection.phase = "processing"
        case .validationUpdated: projection.validation = event.payload.validation
        case .runCompleted, .runFailed, .runCancelled:
            projection.terminalReason = event.payload.reason
            if ["compacting", "model_retry"].contains(projection.phase ?? "") { projection.phase = nil }
        case .runStarted, .phaseChanged:
            if let phase = event.payload.phase { projection.phase = phase }
        }
    }

    private mutating func applyActivity(_ event: AgentTraceEvent) {
        let spanId = event.spanId ?? event.payload.callId ?? event.eventId
        let isFinished = event.kind == .toolCompleted || event.kind == .hookCompleted
        if let index = projection.activities.firstIndex(where: {
            $0.spanId == spanId || (event.kind == .toolPermissionResolved && event.payload.permissionRequestId != nil && $0.permissionRequestId == event.payload.permissionRequestId)
        }) {
            var activity = projection.activities[index]
            activity.status = event.status
            activity.toolName = event.payload.toolName ?? activity.toolName
            activity.summary = event.payload.summary ?? activity.summary
            activity.detail = event.payload.detail ?? activity.detail
            activity.arguments = event.payload.arguments ?? activity.arguments
            activity.result = event.payload.result ?? activity.result
            activity.permissionRequestId = event.payload.permissionRequestId ?? activity.permissionRequestId
            if !event.payload.resources.isEmpty { activity.resources = event.payload.resources }
            if isFinished { activity.finishedSequence = event.sequence }
            projection.activities[index] = activity
        } else {
            projection.activities.append(.init(
                spanId: spanId, toolName: event.payload.toolName, status: event.status,
                summary: event.payload.summary, detail: event.payload.detail,
                arguments: event.payload.arguments, result: event.payload.result,
                resources: event.payload.resources, permissionRequestId: event.payload.permissionRequestId,
                startedSequence: event.sequence, finishedSequence: isFinished ? event.sequence : nil
            ))
        }
    }
}

nonisolated public struct AgentTraceContext: Sendable {
    public private(set) var traceId, runId, conversationId, turnId: String
    public private(set) var messageId: String?
    private var nextSequence: UInt64

    public init(conversationId: String, messageId: String? = nil) {
        let id = UUID().uuidString
        traceId = "trace_\(id)"; runId = "run_\(id)"; self.conversationId = conversationId
        self.messageId = messageId ?? "assistant_\(id)"; turnId = "turn_\(id)"; nextSequence = 1
    }

    public mutating func adopt(_ event: AgentTraceEvent) {
        traceId = event.traceId; runId = event.runId; conversationId = event.conversationId
        messageId = event.messageId; turnId = event.turnId; nextSequence = max(nextSequence, event.sequence &+ 1)
    }

    public mutating func makeEvent(kind: AgentTraceKind, status: AgentTraceStatus = .running, visibility: AgentTraceVisibility = .summary, spanId: String? = nil, payload: AgentTracePayload = .init()) -> AgentTraceEvent {
        defer { nextSequence &+= 1 }
        return AgentTraceEvent(traceId: traceId, runId: runId, conversationId: conversationId, messageId: messageId, turnId: turnId, sequence: nextSequence, kind: kind, spanId: spanId, parentSpanId: turnId, status: status, visibility: visibility, payload: payload)
    }
}

nonisolated public enum AgentTraceAdapter {
    public static func decodeNestedTrace(from object: [String: Any]) -> AgentTraceEvent? {
        let candidate = (object["trace"] as? [String: Any]) ?? object
        guard candidate["schema_version"] != nil, JSONSerialization.isValidJSONObject(candidate),
              let data = try? JSONSerialization.data(withJSONObject: candidate) else { return nil }
        return try? AppleJSONCodec.decoder.decode(AgentTraceEvent.self, from: data)
    }

    public static func web(_ event: WebAgentStreamEvent, context: inout AgentTraceContext) -> [AgentTraceEvent] {
        switch event {
        case .coreTurnTerminal(_, let trace):
            guard let trace else { return [] }
            context.adopt(trace); return [trace]
        case .coreTaskUpdated, .corePermissionProjectionUpdated, .coreMemoryRuntimeProjectionUpdated,
             .contextUsageUpdated, .submissionReceipt, .assistantJournalCommitted, .assistantRunTerminalSealed,
             .delegatedPermissionRequest, .externalSessionStarted, .v2StreamReset, .v2TextDelta, .v2ReasoningDelta, .v2TurnCompleted:
            return []
        case .v2SessionStarted(let sessionId):
            return [context.makeEvent(kind: .runStarted, status: .running, payload: .init(summary: sessionId.isEmpty ? "session_started" : sessionId))]
        case .v2ToolStarted(let callID, let name):
            let span = callID.isEmpty ? UUID().uuidString : callID
            return [context.makeEvent(kind: .toolStarted, status: .running, spanId: span, payload: .init(summary: name, toolName: name, callId: span))]
        case .v2ToolFinished(let callID, let name, let isError, let summary):
            let span = callID.isEmpty ? UUID().uuidString : callID
            return [context.makeEvent(kind: .toolCompleted, status: isError ? .failed : .succeeded, spanId: span, payload: .init(summary: summary.isEmpty ? name : summary, toolName: name, callId: span))]
        case .v2PermissionRequested(let requestID, let tool, let reason, _, _, _, _):
            let span = requestID.isEmpty ? UUID().uuidString : requestID
            return [context.makeEvent(kind: .toolPermissionRequested, status: .waiting, spanId: span, payload: .init(summary: reason.isEmpty ? tool : reason, toolName: tool, callId: span, permissionRequestId: span))]
        case .v2UserQuestion(let requestID, let question, let options):
            let span = requestID.isEmpty ? UUID().uuidString : requestID
            return [context.makeEvent(kind: .phaseChanged, status: .waiting, spanId: span, payload: .init(phase: "awaiting_user_input", summary: question, detail: options.isEmpty ? nil : options.joined(separator: ", "), callId: span))]
        case .v2UiSurface(let snapshot):
            var surfaceID = "ui_surface"; var summary = "ui_surface"
            if case .object(let root) = snapshot {
                if case .object(let identity)? = root["identity"], case .string(let sid)? = identity["surface_id"], !sid.isEmpty { surfaceID = sid }
                if case .string(let s)? = root["summary"], !s.isEmpty { summary = s }
                else if case .string(let p)? = root["phase"], !p.isEmpty { summary = p }
            }
            return [context.makeEvent(kind: .toolProgress, status: .running, spanId: surfaceID, payload: .init(summary: summary, toolName: "intelligent_ui", callId: surfaceID, result: snapshot))]
        case .v2Compacted(let summary):
            return [context.makeEvent(kind: .contextCompacted, status: .running, payload: .init(phase: "compacting", summary: summary.isEmpty ? "context_compacted" : summary))]
        case .trace(let trace):
            context.adopt(trace); return [trace]
        case .permissionRequest(let request, _):
            let display = request.message.isEmpty ? request.reason : request.message
            return [context.makeEvent(kind: .toolPermissionRequested, status: .waiting, spanId: request.id, payload: .init(summary: display, toolName: request.toolName, callId: request.id, arguments: .object(["args_preview": .string(request.argsPreview)]), permissionRequestId: request.id, permissionScope: request.match))]
        case .deviceToolRequest(let request, _):
            return [context.makeEvent(kind: .toolPermissionRequested, status: .waiting, spanId: request.id, payload: .init(summary: "Device approval required", toolName: request.toolName, callId: request.id, arguments: request.arguments, permissionRequestId: request.id, permissionScope: request.capability?.rawValue))]
        case .error(let message):
            return [context.makeEvent(kind: .runFailed, status: .failed, payload: .init(summary: message, reason: message))]
        }
    }

    public static func permissionResolved(requestId: String, toolName: String, allowed: Bool, context: inout AgentTraceContext) -> AgentTraceEvent {
        context.makeEvent(kind: .toolPermissionResolved, status: allowed ? .running : .failed, spanId: requestId, payload: .init(toolName: toolName, callId: requestId, permissionRequestId: requestId, permissionDecision: allowed ? "allow_once" : "deny"))
    }
}

private extension AgentTraceActivity {
    nonisolated var hostToolStatus: HostAgentToolEvent.Status {
        switch status {
        case .pending, .running: .running
        case .waiting: .permissionRequired
        case .succeeded: .succeeded
        case .failed, .incomplete: .failed
        case .cancelled: .cancelled
        }
    }
}

private extension AgentCoreJSONValue {
    nonisolated var agentTraceDisplayText: String {
        switch self {
        case .string(let v): return v
        case .number(let v): return String(v)
        case .signedInteger(let v): return String(v)
        case .unsignedInteger(let v): return String(v)
        case .bool(let v): return v ? "true" : "false"
        case .object(let values):
            if case .string(let preview)? = values["args_preview"] { return preview }
            if case .string(let text)? = values["text"] { return text }
            return values.keys.sorted().map { "\($0): \(values[$0]?.agentTraceDisplayText ?? "")" }.joined(separator: "\n")
        case .array(let values): return values.map(\.agentTraceDisplayText).joined(separator: "\n")
        case .null: return ""
        }
    }
}

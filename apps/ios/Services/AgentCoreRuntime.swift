// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

#if canImport(NolaCore)
import NolaCore
#endif

nonisolated public enum AgentCorePlatform: String, Codable, Sendable { case cli, ios, android, other }

nonisolated public enum AgentCoreExecutionMode: String, Codable, Sendable {
    case deviceLocal = "device_local", hostRemote = "host_remote", hybrid
}

nonisolated public enum AgentCoreInputOrigin: String, Codable, Sendable {
    case unknown
    case interactiveUser = "interactive_user"
    case goalInteractiveUser = "goal_interactive_user"
    case goalContinuation = "goal_continuation"
    case scheduledAction = "scheduled_action"
    case replay
    case systemRecovery = "system_recovery"
    case delegatedAgent = "delegated_agent"

    public var isAutomated: Bool {
        switch self {
        case .scheduledAction, .replay, .systemRecovery, .delegatedAgent, .goalContinuation: true
        case .unknown, .interactiveUser, .goalInteractiveUser: false
        }
    }
}

nonisolated public enum AgentCoreInputSubmissionError: LocalizedError, Equatable {
    case unsupportedOrigin(AgentCoreInputOrigin)
    public var errorDescription: String? {
        switch self { case .unsupportedOrigin(let origin): "Agent input origin cannot start this turn: \(origin.rawValue)" }
    }
}

nonisolated public enum AgentCoreCapability: String, Codable, Sendable {
    case skillContext = "skill_context", none
    case filesRead = "files_read", filesWrite = "files_write"
    case process, network, background, camera, microphone, photos, location, calendar, reminders, contacts, health, notifications, clipboard, computer
}

nonisolated public enum AgentCorePermissionDecision: String, Codable, Sendable {
    case allowOnce = "allow_once", allowConversation = "allow_conversation", allowAlways = "allow_always", deny
}

nonisolated public enum IOSPermissionMode: String, CaseIterable, Codable, Identifiable, Sendable {
    case workspaceAuto = "workspace_auto", cautious, allowAll = "allow_all"

    public var id: String { rawValue }
    public var autoApprove: Bool { true }
    public var networkPolicy: String { self == .allowAll ? "allow" : "ask" }

    public var title: String {
        switch self {
        case .workspaceAuto: NSLocalizedString("permission.mode.workspace_auto", value: "Workspace Auto", comment: "Workspace auto permission mode")
        case .cautious: NSLocalizedString("permission.mode.cautious", value: "Cautious", comment: "Cautious permission mode")
        case .allowAll: NSLocalizedString("permission.mode.allow_all", value: "Allow All", comment: "Allow all permission mode")
        }
    }

    public var detail: String {
        switch self {
        case .workspaceAuto: NSLocalizedString("permission.mode.workspace_auto.detail", value: "Auto-allow inside workspace sandbox; ask for sensitive paths, destructive commands, or actions outside the workspace.", comment: "Workspace auto permission mode detail")
        case .cautious: NSLocalizedString("permission.mode.cautious.detail", value: "Confirm deletion, overwrites, sensitive data access, outgoing content, and new connections. Ordinary reads and new files proceed.", comment: "Cautious permission mode detail")
        case .allowAll: NSLocalizedString("permission.mode.allow_all.detail", value: "No Nola approval prompts in this conversation. System permissions still apply.", comment: "Allow all permission mode detail")
        }
    }
}

nonisolated public struct AgentCorePermissionSpec: Codable, Sendable, Equatable {
    public var capability: AgentCoreCapability
    public var rationale: String
    public var scope: String?
    public var requiresUserConsent: Bool

    public init(capability: AgentCoreCapability, rationale: String = "", scope: String? = nil, requiresUserConsent: Bool = true) {
        self.capability = capability; self.rationale = rationale; self.scope = scope; self.requiresUserConsent = requiresUserConsent
    }

    enum CodingKeys: String, CodingKey {
        case capability, rationale, scope, requiresUserConsent = "requires_user_consent"
    }
}

nonisolated public struct AgentCoreToolCall: Codable, Sendable, Equatable {
    public var id: String
    public var name: String
    public var arguments: AgentCoreJSONValue
    public var permission: AgentCorePermissionSpec?

    public init(id: String = "", name: String, arguments: AgentCoreJSONValue = .object([:]), permission: AgentCorePermissionSpec? = nil) {
        self.id = id; self.name = name; self.arguments = arguments; self.permission = permission
    }
}

nonisolated public struct AgentCoreMessage: Codable, Sendable, Equatable {
    public var role: String
    public var content: String
    public var name: String?
    var contextKind: AgentCoreContextComponentKind? = nil
    var contextSourceID: String? = nil
    var contextSystemSource: String? = nil
    public var toolCallId: String?
    public var toolCalls: [AgentCoreToolCall]

    public init(role: String, content: String, name: String? = nil, toolCallId: String? = nil, toolCalls: [AgentCoreToolCall] = []) {
        self.role = role; self.content = content; self.name = name; self.toolCallId = toolCallId; self.toolCalls = toolCalls
    }

    enum CodingKeys: String, CodingKey { case role, content, name, toolCallId = "tool_call_id", toolCalls = "tool_calls" }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        role = try c.decode(String.self, forKey: .role)
        content = try c.decode(String.self, forKey: .content)
        name = try c.decodeIfPresent(String.self, forKey: .name)
        toolCallId = try c.decodeIfPresent(String.self, forKey: .toolCallId)
        toolCalls = try c.decodeIfPresent([AgentCoreToolCall].self, forKey: .toolCalls) ?? []
    }
}

nonisolated public struct AgentCoreTokenUsage: Codable, Sendable, Equatable {
    public var promptTokens, cachedInputTokens, cacheWriteInputTokens, completionTokens, totalTokens, reasoningTokens: Int?

    public init(promptTokens: Int? = nil, cachedInputTokens: Int? = nil, cacheWriteInputTokens: Int? = nil, completionTokens: Int? = nil, totalTokens: Int? = nil, reasoningTokens: Int? = nil) {
        self.promptTokens = promptTokens; self.cachedInputTokens = cachedInputTokens; self.cacheWriteInputTokens = cacheWriteInputTokens
        self.completionTokens = completionTokens; self.totalTokens = totalTokens; self.reasoningTokens = reasoningTokens
    }

    enum CodingKeys: String, CodingKey {
        case promptTokens = "prompt_tokens", cachedInputTokens = "cached_input_tokens", cacheWriteInputTokens = "cache_write_input_tokens"
        case completionTokens = "completion_tokens", totalTokens = "total_tokens", reasoningTokens = "reasoning_tokens"
    }
}

nonisolated public struct AgentCorePromptCacheDiagnostic: Codable, Sendable, Equatable {
    var cacheUsage: IOSConversationProjectionV1.CacheUsage? = nil
    public let schemaVersion: UInt32
    public let status: String
    public let identityStable: Bool
    public let identitySHA256: String?
    public let reasons: [String]
    public let fragmentChanges: [AgentCorePromptCacheFragmentChange]?
    public let cacheReadInputTokens, cacheWriteInputTokens: Int?

    enum CodingKeys: String, CodingKey {
        case cacheUsage, schemaVersion, status, identityStable, reasons, fragmentChanges, cacheReadInputTokens, cacheWriteInputTokens
        case identitySHA256 = "identitySha256"
    }
}

nonisolated public struct AgentCorePromptCacheFragmentChange: Codable, Sendable, Equatable {
    public let fragmentId, kind: String
}

nonisolated public struct AgentCoreRuntimeConfig: Codable, Sendable {
    static let localHostID = "ios-local"
    public var platform: AgentCorePlatform
    public var executionMode: AgentCoreExecutionMode
    public var hostId, model, stablePromptDigest: String?
    public var promptFragmentIds: [String]
    public var stablePromptFragmentDigests: [String: String]?
    public var maxIterations: Int
    public var contextWindowTokens: Int?
    public var reservedOutputTokens: Int
    public var grantedCapabilities: [AgentCoreCapability]
    public var permissionProfile: IOSPermissionMode

    public init(
        platform: AgentCorePlatform = .ios, executionMode: AgentCoreExecutionMode = .deviceLocal,
        hostId: String? = nil, model: String? = nil, stablePromptDigest: String? = nil,
        promptFragmentIds: [String] = [], stablePromptFragmentDigests: [String: String]? = nil,
        maxIterations: Int = 0, contextWindowTokens: Int? = nil, reservedOutputTokens: Int = 4_096,
        grantedCapabilities: [AgentCoreCapability] = [.network], permissionProfile: IOSPermissionMode = .workspaceAuto
    ) {
        self.platform = platform; self.executionMode = executionMode; self.hostId = hostId; self.model = model
        self.stablePromptDigest = stablePromptDigest; self.promptFragmentIds = promptFragmentIds
        self.stablePromptFragmentDigests = stablePromptFragmentDigests; self.maxIterations = maxIterations
        self.contextWindowTokens = contextWindowTokens; self.reservedOutputTokens = reservedOutputTokens
        self.grantedCapabilities = grantedCapabilities; self.permissionProfile = permissionProfile
    }

    enum CodingKeys: String, CodingKey {
        case platform, model
        case executionMode = "execution_mode", hostId = "host_id", stablePromptDigest = "stable_prompt_digest"
        case promptFragmentIds = "prompt_fragment_ids", stablePromptFragmentDigests = "stable_prompt_fragment_digests"
        case maxIterations = "max_iterations", contextWindowTokens = "context_window_tokens", reservedOutputTokens = "reserved_output_tokens"
        case grantedCapabilities = "granted_capabilities", permissionProfile = "permission_profile"
    }
}

nonisolated public struct AgentCoreEvent: Codable, Sendable {
    public let type: String
    public let phase, sessionId, turnId, requestId, callId, toolName, authorization, rationale, scope, content, thinking, reason, code, message: String?
    public let iteration, estimatedContextTokens, contextWindowTokens, reservedOutputTokens: Int?
    public let messages: [AgentCoreMessage]?
    public let tools: [AgentCoreJSONValue]?
    public let capability: AgentCoreCapability?
    public let arguments, grant: AgentCoreJSONValue?
    public let isError, cancelled: Bool?
    public let decision: AgentCorePermissionDecision?

    enum CodingKeys: String, CodingKey {
        case type, phase, iteration, messages, tools, capability, authorization, rationale, scope, decision, arguments, grant, content, thinking, reason, code, message
        case sessionId = "session_id", turnId = "turn_id", estimatedContextTokens = "estimated_context_tokens"
        case contextWindowTokens = "context_window_tokens", reservedOutputTokens = "reserved_output_tokens"
        case requestId = "request_id", callId = "call_id", toolName = "tool_name", isError = "is_error", cancelled
    }
}

nonisolated public extension AgentCoreTaskEventEnvelope {
    static func decodeCore(from value: AgentCoreJSONValue) -> Self? {
        guard case .object(let envelope) = value,
              case .object(let cursor)? = envelope["cursor"],
              case .object(var event)? = envelope["event"],
              case .string("task_updated")? = event["type"] else { return nil }
        event["protocol_version"] = .signedInteger(1)
        event["type"] = .string("core_task_updated")
        event["cursor"] = cursor["sequence"]
        for key in ["session_id", "turn_id", "revision"] { event[key] = envelope[key] }
        return decodeHost(from: .object(event))
    }

    static func decodeHost(from value: AgentCoreJSONValue) -> Self? {
        guard case .object(let envelope) = value, envelope["event"] == nil,
              let data = try? AppleJSONCodec.encoder.encode(value) else { return nil }
        return try? AppleJSONCodec.decoder.decode(Self.self, from: data)
    }
}

nonisolated public enum AgentCoreTaskProjectionApplyResult: Equatable, Sendable {
    case applied, stale, identityMismatch, invalidOwner, invalidTransition
}

nonisolated public struct AgentCoreTaskProjectionReducer: Sendable {
    public private(set) var projection = AgentCoreTaskProjection()
    public init() {}

    @discardableResult
    public mutating func restore(_ restored: AgentCoreTaskProjection, expectedSessionId: String, expectedTurnId: String? = nil) -> AgentCoreTaskProjectionApplyResult {
        guard restored.isConsistent, restored.tasks.values.allSatisfy({
            $0.ownerSessionId == expectedSessionId && (expectedTurnId == nil || $0.ownerTurnId == expectedTurnId)
        }) else { return .invalidOwner }
        guard restored.revision >= projection.revision else { return .stale }
        projection = restored
        return .applied
    }

    @discardableResult
    public mutating func apply(_ envelope: AgentCoreTaskEventEnvelope, expectedSessionId: String, expectedTurnId: String? = nil) -> AgentCoreTaskProjectionApplyResult {
        guard envelope.sessionId == expectedSessionId, expectedTurnId == nil || envelope.turnId == expectedTurnId else { return .identityMismatch }
        let task = envelope.task
        guard task.isValid, task.ownerSessionId == envelope.sessionId, task.ownerTurnId == envelope.turnId else { return .invalidOwner }
        guard envelope.taskProjectionRevision > projection.revision else { return .stale }
        if let current = projection.tasks[task.id] {
            guard current.ownerSessionId == task.ownerSessionId, current.ownerTurnId == task.ownerTurnId,
                  current.kind == task.kind, !current.state.isTerminal,
                  Self.canTransition(from: current.state, to: task.state),
                  current.progress.map({ old in task.progress.map { $0 >= old } ?? false }) != false,
                  !current.cancelRequested || task.cancelRequested else { return .invalidTransition }
        } else if task.state.isTerminal {
            return .invalidTransition
        }
        projection.revision = envelope.taskProjectionRevision
        if projection.tasks[task.id] == nil { projection.order.append(task.id) }
        projection.tasks[task.id] = task
        if let guidance = envelope.guidance {
            var queues = projection.guidance ?? [:]
            queues[task.id] = guidance
            projection.guidance = queues
        }
        return .applied
    }

    private static func canTransition(from current: AgentCoreTaskState, to next: AgentCoreTaskState) -> Bool {
        if next == .sealed { return !current.isTerminal }
        switch current {
        case .queued: return true
        case .running, .waiting: return next != .queued
        case .suspended: return [.suspended, .running, .failed, .cancelled].contains(next)
        case .retryWaiting: return [.retryWaiting, .running, .failed, .cancelled].contains(next)
        case .completed, .sealed, .failed, .cancelled: return false
        }
    }
}

nonisolated public enum AgentCoreTaskProjectionMeta {
    public static let conversationMetaKey = "agentCoreTaskProjection.v1"
    private struct Payload: Codable { let assistantMessageId: UUID; let projection: AgentCoreTaskProjection }

    public static func encode(_ projection: AgentCoreTaskProjection, assistantMessageId: UUID) -> String? {
        guard !projection.tasks.isEmpty,
              let data = try? AppleJSONCodec.encoder.encode(Payload(assistantMessageId: assistantMessageId, projection: projection)) else { return nil }
        return data.base64EncodedString()
    }

    public static func decode(from meta: [String: String]?, assistantMessageId: UUID) -> AgentCoreTaskProjection? {
        guard let encoded = meta?[conversationMetaKey], let data = Data(base64Encoded: encoded),
              let payload = try? AppleJSONCodec.decoder.decode(Payload.self, from: data),
              payload.assistantMessageId == assistantMessageId else { return nil }
        return payload.projection
    }
}

nonisolated public struct AgentCoreSnapshot: Codable, Sendable {
    public let platform: AgentCorePlatform
    public let executionMode: AgentCoreExecutionMode
    public let hostId, sessionId, turnId: String?
    public let phase: String
    public let iteration, messageCount, estimatedContextTokens, pendingToolCount: Int
    public let contextWindowTokens: Int?
    public let contextUsagePercent: Double?
    public let sessionClosing, sessionClosed, awaitingPermission, awaitingHostCall: Bool
    public let usage: AgentCoreTokenUsage
    public let promptCacheDiagnostic: AgentCorePromptCacheDiagnostic?
    public let tasks: AgentCoreTaskProjection?
    public let permissions: AgentCorePermissionProjection?

    enum CodingKeys: String, CodingKey {
        case platform, phase, iteration, usage, tasks, permissions
        case promptCacheDiagnostic = "prompt_cache_diagnostic", executionMode = "execution_mode", hostId = "host_id"
        case sessionId = "session_id", turnId = "turn_id", messageCount = "message_count"
        case estimatedContextTokens = "estimated_context_tokens", contextWindowTokens = "context_window_tokens"
        case contextUsagePercent = "context_usage_percent", pendingToolCount = "pending_tool_count"
        case sessionClosing = "session_closing", sessionClosed = "session_closed"
        case awaitingPermission = "awaiting_permission", awaitingHostCall = "awaiting_host_call"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        platform = try c.decode(AgentCorePlatform.self, forKey: .platform)
        executionMode = try c.decode(AgentCoreExecutionMode.self, forKey: .executionMode)
        hostId = try c.decodeIfPresent(String.self, forKey: .hostId)
        phase = try c.decode(String.self, forKey: .phase)
        sessionId = try c.decodeIfPresent(String.self, forKey: .sessionId)
        turnId = try c.decodeIfPresent(String.self, forKey: .turnId)
        iteration = try c.decodeIfPresent(Int.self, forKey: .iteration) ?? 0
        messageCount = try c.decodeIfPresent(Int.self, forKey: .messageCount) ?? 0
        estimatedContextTokens = try c.decodeIfPresent(Int.self, forKey: .estimatedContextTokens) ?? 0
        contextWindowTokens = try c.decodeIfPresent(Int.self, forKey: .contextWindowTokens)
        contextUsagePercent = try c.decodeIfPresent(Double.self, forKey: .contextUsagePercent)
        pendingToolCount = try c.decodeIfPresent(Int.self, forKey: .pendingToolCount) ?? 0
        sessionClosing = try c.decodeIfPresent(Bool.self, forKey: .sessionClosing) ?? false
        sessionClosed = try c.decodeIfPresent(Bool.self, forKey: .sessionClosed) ?? false
        awaitingPermission = try c.decodeIfPresent(Bool.self, forKey: .awaitingPermission) ?? false
        awaitingHostCall = try c.decodeIfPresent(Bool.self, forKey: .awaitingHostCall) ?? false
        usage = try c.decode(AgentCoreTokenUsage.self, forKey: .usage)
        promptCacheDiagnostic = try c.decodeIfPresent(AgentCorePromptCacheDiagnostic.self, forKey: .promptCacheDiagnostic)
        tasks = try c.decodeIfPresent(AgentCoreTaskProjection.self, forKey: .tasks)
        permissions = try c.decodeIfPresent(AgentCorePermissionProjection.self, forKey: .permissions)
    }
}

nonisolated public struct AgentCorePermissionProjection: Codable, Sendable {
    public let revision: UInt64
    public let pending: [AgentCorePendingPermissionRequest]
    public var activePolicy: AgentActivePermissionPolicy? = nil
    enum CodingKeys: String, CodingKey { case revision, pending, activePolicy = "active_policy" }
}

nonisolated public struct AgentActivePermissionPolicy: Codable, Sendable {
    public let runID: String
    public let configurationRevision: Int64
    public let profile: IOSPermissionMode
    enum CodingKeys: String, CodingKey { case runID = "run_id", configurationRevision = "configuration_revision", profile }
}

nonisolated public struct AgentPermissionInstruction: Codable, Equatable, Sendable {
    public let permissionRequestId, instruction: String
    enum CodingKeys: String, CodingKey { case permissionRequestId = "permission_request_id", instruction }

    public static func decodeCore(_ value: AgentCoreJSONValue?) -> [Self]? {
        guard let value else { return [] }
        guard let data = try? AppleJSONCodec.encoder.encode(value),
              let object = try? JSONSerialization.jsonObject(with: data) else { return nil }
        return decode(object)
    }

    public static func decode(_ value: Any?) -> [Self]? {
        guard let value else { return [] }
        guard let records = value as? [[String: Any]],
              records.allSatisfy({ Set($0.keys) == ["permission_request_id", "instruction"] }),
              let data = try? JSONSerialization.data(withJSONObject: records),
              let result = try? AppleJSONCodec.decoder.decode([Self].self, from: data),
              result.allSatisfy({ !$0.permissionRequestId.isEmpty && !$0.instruction.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else { return nil }
        return result
    }
}

nonisolated public struct AgentCorePendingPermissionRequest: Codable, Sendable {
    public let allowConversation: Bool
    public let requestId, turnId, callId, capabilityId, resource, permissionDomain, rationale: String
    public let arguments, evaluation: AgentCoreJSONValue
    public let permissionInstructions: [AgentPermissionInstruction]?

    enum CodingKeys: String, CodingKey {
        case resource, arguments, rationale, evaluation
        case allowConversation = "allow_conversation", permissionInstructions = "permission_instructions"
        case permissionDomain = "permission_domain", requestId = "request_id", turnId = "turn_id"
        case callId = "call_id", capabilityId = "capability_id"
    }
}

nonisolated public struct AgentCoreContextPlanInput: Codable, Sendable {
    public var contextWindowTokens, tokenThreshold, promptTokenLimit: Int?
    public var reservedOutputTokens, estimatedTokens, messageCount, thresholdPercent, keepRecentMessages, minMessagesBeforeCompaction: Int
    public var adaptiveLongHistory: Bool

    public init(
        contextWindowTokens: Int?, tokenThreshold: Int? = nil, promptTokenLimit: Int? = nil,
        reservedOutputTokens: Int = 4_096, estimatedTokens: Int, messageCount: Int,
        thresholdPercent: Int = 60, keepRecentMessages: Int = 8, minMessagesBeforeCompaction: Int = 4, adaptiveLongHistory: Bool = true
    ) {
        self.contextWindowTokens = contextWindowTokens; self.tokenThreshold = tokenThreshold; self.promptTokenLimit = promptTokenLimit
        self.reservedOutputTokens = reservedOutputTokens; self.estimatedTokens = estimatedTokens; self.messageCount = messageCount
        self.thresholdPercent = thresholdPercent; self.keepRecentMessages = keepRecentMessages
        self.minMessagesBeforeCompaction = minMessagesBeforeCompaction; self.adaptiveLongHistory = adaptiveLongHistory
    }

    enum CodingKeys: String, CodingKey {
        case contextWindowTokens = "context_window_tokens", tokenThreshold = "token_threshold", promptTokenLimit = "prompt_token_limit"
        case reservedOutputTokens = "reserved_output_tokens", estimatedTokens = "estimated_tokens", messageCount = "message_count"
        case thresholdPercent = "threshold_percent", keepRecentMessages = "keep_recent_messages"
        case minMessagesBeforeCompaction = "min_messages_before_compaction", adaptiveLongHistory = "adaptive_long_history"
    }
}

nonisolated public struct AgentCoreContextPlan: Codable, Sendable {
    public let shouldCompact, hardLimitReached: Bool
    public let triggerTokens, promptTokenLimit, targetTokens, keepRecentMessages, archiveMessageCount: Int
    public let usagePercent: Double?
    public let reason: String

    enum CodingKeys: String, CodingKey {
        case reason
        case shouldCompact = "should_compact", hardLimitReached = "hard_limit_reached", triggerTokens = "trigger_tokens"
        case promptTokenLimit = "prompt_token_limit", targetTokens = "target_tokens", keepRecentMessages = "keep_recent_messages"
        case archiveMessageCount = "archive_message_count", usagePercent = "usage_percent"
    }
}

nonisolated public enum AgentCoreContextPrepareMode: String, Codable, Sendable {
    case normal, contextLimitRecovery = "context_limit_recovery", forceSummary = "force_summary"
}

nonisolated public enum AgentCoreContextPlatform: String, Codable, Sendable {
    case ios, android, macos, cli, web, host, shared, unknown
}

nonisolated public enum AgentCoreContextComponentKind: String, Codable, Sendable {
    case system, memory, skill, document, mcp, attachment
    case mainExpertSelection = "main_expert_selection", promptTemplate = "prompt_template"
    case sessionMemory = "session_memory", userPreference = "user_preference"
    case personalIntelligence = "personal_intelligence", webRetrieval = "web_retrieval", platformData = "platform_data"
}

nonisolated public struct AgentCoreContextComponentSource: Codable, Sendable, Equatable {
    public var platform: AgentCoreContextPlatform?
    public var uri, title, mimeType, observedAt, authorization: String?
    public var maximumAgeMinutes: UInt64?

    public init(platform: AgentCoreContextPlatform? = nil, uri: String? = nil, title: String? = nil, mimeType: String? = nil, observedAt: String? = nil, authorization: String? = nil, maximumAgeMinutes: UInt64? = nil) {
        self.platform = platform; self.uri = uri; self.title = title; self.mimeType = mimeType
        self.observedAt = observedAt; self.authorization = authorization; self.maximumAgeMinutes = maximumAgeMinutes
    }

    enum CodingKeys: String, CodingKey {
        case platform, uri, title, authorization
        case mimeType = "mime_type", observedAt = "observed_at", maximumAgeMinutes = "maximum_age_minutes"
    }
}

nonisolated public struct AgentCoreContextComponent: Codable, Sendable, Equatable {
    public var kind: AgentCoreContextComponentKind
    public var id: String
    public var content: AgentCoreJSONValue
    public var contextSourceID, contextSystemSource: String?
    public var source: AgentCoreContextComponentSource?

    enum CodingKeys: String, CodingKey {
        case kind, id, content, source
        case contextSourceID = "context_source_id", contextSystemSource = "context_system_source"
    }

    public init(kind: AgentCoreContextComponentKind, id: String, content: AgentCoreJSONValue, contextSourceID: String? = nil, contextSystemSource: String? = nil, source: AgentCoreContextComponentSource? = nil) {
        self.kind = kind; self.id = id; self.content = content
        self.contextSourceID = contextSourceID; self.contextSystemSource = contextSystemSource; self.source = source
    }
}

nonisolated public struct AgentCoreContextPrepareMessage: Codable, Sendable, Equatable {
    public var id, role, content: String
    public var name, toolCallId: String?
    var contextKind: AgentCoreContextComponentKind? = nil
    var contextSourceID, contextSystemSource: String?
    public var toolCalls: [AgentCoreToolCall]
    public var ephemeral, nolaEphemeral: Bool

    public init(id: String, role: String, content: String, name: String? = nil, toolCallId: String? = nil, toolCalls: [AgentCoreToolCall] = [], ephemeral: Bool = false, nolaEphemeral: Bool = false) {
        self.id = id; self.role = role; self.content = content; self.name = name
        self.toolCallId = toolCallId; self.toolCalls = toolCalls; self.ephemeral = ephemeral; self.nolaEphemeral = nolaEphemeral
    }

    enum CodingKeys: String, CodingKey {
        case id, role, content, name, ephemeral
        case contextKind = "context_kind", contextSourceID = "context_source_id", contextSystemSource = "context_system_source"
        case toolCallId = "tool_call_id", toolCalls = "tool_calls", nolaEphemeral = "_nola_ephemeral"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        role = try c.decode(String.self, forKey: .role)
        content = try c.decodeIfPresent(String.self, forKey: .content) ?? ""
        name = try c.decodeIfPresent(String.self, forKey: .name)
        contextKind = try c.decodeIfPresent(AgentCoreContextComponentKind.self, forKey: .contextKind)
        contextSourceID = try c.decodeIfPresent(String.self, forKey: .contextSourceID)
        contextSystemSource = try c.decodeIfPresent(String.self, forKey: .contextSystemSource)
        toolCallId = try c.decodeIfPresent(String.self, forKey: .toolCallId)
        toolCalls = try c.decodeIfPresent([AgentCoreToolCall].self, forKey: .toolCalls) ?? []
        ephemeral = try c.decodeIfPresent(Bool.self, forKey: .ephemeral) ?? false
        nolaEphemeral = try c.decodeIfPresent(Bool.self, forKey: .nolaEphemeral) ?? false
    }
}

nonisolated public struct AgentCoreContextPrepareBudget: Codable, Sendable, Equatable {
    public var contextWindowTokens, promptTokenLimit, tokenThreshold, reservedOutputTokens, thresholdPercent, minMessagesBeforeCompaction, compactedToolChars, compactedAssistantChars: Int?
    public var keepRecentMessages: Int

    public init(contextWindowTokens: Int?, promptTokenLimit: Int? = nil, tokenThreshold: Int? = nil, reservedOutputTokens: Int? = nil, thresholdPercent: Int? = nil, keepRecentMessages: Int = 8, minMessagesBeforeCompaction: Int? = nil, compactedToolChars: Int? = nil, compactedAssistantChars: Int? = nil) {
        self.contextWindowTokens = contextWindowTokens; self.promptTokenLimit = promptTokenLimit; self.tokenThreshold = tokenThreshold
        self.reservedOutputTokens = reservedOutputTokens; self.thresholdPercent = thresholdPercent; self.keepRecentMessages = keepRecentMessages
        self.minMessagesBeforeCompaction = minMessagesBeforeCompaction; self.compactedToolChars = compactedToolChars; self.compactedAssistantChars = compactedAssistantChars
    }

    enum CodingKeys: String, CodingKey {
        case contextWindowTokens = "context_window_tokens", promptTokenLimit = "prompt_token_limit", tokenThreshold = "token_threshold"
        case reservedOutputTokens = "reserved_output_tokens", thresholdPercent = "threshold_percent", keepRecentMessages = "keep_recent_messages"
        case minMessagesBeforeCompaction = "min_messages_before_compaction", compactedToolChars = "compacted_tool_chars", compactedAssistantChars = "compacted_assistant_chars"
    }
}

nonisolated public struct AgentCoreContextPrepareInput: Codable, Sendable, Equatable {
    public var schemaVersion: Int
    public var messages: [AgentCoreContextPrepareMessage]
    public var tools: [AgentCoreJSONValue]
    public var platform: AgentCoreContextPlatform
    public var components: [AgentCoreContextComponent]
    public var budget: AgentCoreContextPrepareBudget
    public var mode: AgentCoreContextPrepareMode
    public var existingSummary: String?

    public init(schemaVersion: Int = 1, messages: [AgentCoreContextPrepareMessage], tools: [AgentCoreJSONValue] = [], platform: AgentCoreContextPlatform = .unknown, components: [AgentCoreContextComponent] = [], budget: AgentCoreContextPrepareBudget, mode: AgentCoreContextPrepareMode = .normal, existingSummary: String? = nil) {
        self.schemaVersion = schemaVersion; self.messages = messages; self.tools = tools; self.platform = platform
        self.components = components; self.budget = budget; self.mode = mode; self.existingSummary = existingSummary
    }

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version", messages, tools, platform, components, budget, mode, existingSummary = "existing_summary"
    }
}

public typealias AgentCoreContextPrepareMetrics = AppleContextMetrics
public typealias AgentCoreContextComponentMetric = AppleContextComponentMetric<AgentCoreContextComponentKind>
public typealias AgentCoreContextPrepareResponse = AppleContextResponse<AgentCoreContextPrepareMessage, AgentCoreJSONValue, AgentCoreContextComponentKind>

nonisolated public enum AgentCoreRuntimeError: LocalizedError {
    case libraryUnavailable, incompatibleABI(UInt32), runtimeCreationFailed, missingResult, invalidUTF8
    case core(String), coreProtocol(message: String, code: String, category: String)

    public var errorDescription: String? {
        switch self {
        case .libraryUnavailable: "NolaCore static library is unavailable"
        case .incompatibleABI(let version): "Unsupported NolaCore ABI version: \(version)"
        case .runtimeCreationFailed: "Failed to create NolaCore agent runtime"
        case .missingResult: "NolaCore returned no result"
        case .invalidUTF8: "NolaCore returned invalid UTF-8"
        case .core(let message), .coreProtocol(let message, _, _): message
        }
    }
}

nonisolated public enum AgentCoreContextEngine {
    public static func contextPlan(_ input: AgentCoreContextPlanInput) -> AgentCoreContextPlan? {
#if canImport(NolaCore)
        guard nola_core_context_engine_abi_version() == 1,
              let data = try? AppleJSONCodec.encoder.encode(input),
              let pointer = data.withUnsafeBytes({ nola_core_context_plan($0.bindMemory(to: UInt8.self).baseAddress, $0.count) }) else { return nil }
        defer { nola_core_free_c_string(pointer) }
        guard let json = String(validatingUTF8: pointer) else { return nil }
        return try? AppleJSONCodec.decoder.decode(AgentCoreContextPlan.self, from: Data(json.utf8))
#else
        return nil
#endif
    }

    public static func contextPrepare(_ input: AgentCoreContextPrepareInput) -> AgentCoreContextPrepareResponse? {
        AppleContextPreparation.prepare(input, as: AgentCoreContextPrepareResponse.self)
    }
}

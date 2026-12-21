// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Shared Swift representation of Rust `nola_engine::ConversationSnapshot` and
//   `ConversationControlState` (`schema_version = 1`) for macOS and iOS thin clients.

import Foundation

nonisolated enum AppleConversationPhase: String, Codable, Equatable, Sendable {
    case idle
    case running
    case waitingInteraction = "waiting_interaction"
    case cancelling
    case failed

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .idle
    }
}

nonisolated struct AppleConversationControlState: Codable, Equatable, Sendable {
    var draftText: String
    var draftAttachments: [AppleCanonicalJSONValue] = []
    var draftExperts: [AppleCanonicalJSONValue] = []
    var permissionProfile: String
    var planMode: Bool
    var projectionCursor: UInt64
    var modelOverride: String?
    var reasoningEffort: String?
    var activeToolsetIDs: [String] = []
    var updatedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case draftText = "draft_text"
        case draftAttachments = "draft_attachments"
        case draftExperts = "draft_experts"
        case permissionProfile = "permission_profile"
        case planMode = "plan_mode"
        case projectionCursor = "projection_cursor"
        case modelOverride = "model_override"
        case reasoningEffort = "reasoning_effort"
        case activeToolsetIDs = "active_toolset_ids"
        case updatedAtMs = "updated_at_ms"
    }

    init(
        draftText: String = "",
        draftAttachments: [AppleCanonicalJSONValue] = [],
        draftExperts: [AppleCanonicalJSONValue] = [],
        permissionProfile: String = "cautious",
        planMode: Bool = false,
        projectionCursor: UInt64 = 0,
        modelOverride: String? = nil,
        reasoningEffort: String? = nil,
        activeToolsetIDs: [String] = [],
        updatedAtMs: Int64 = 0
    ) {
        self.draftText = draftText
        self.draftAttachments = draftAttachments
        self.draftExperts = draftExperts
        self.permissionProfile = permissionProfile
        self.planMode = planMode
        self.projectionCursor = projectionCursor
        self.modelOverride = modelOverride
        self.reasoningEffort = reasoningEffort
        self.activeToolsetIDs = activeToolsetIDs
        self.updatedAtMs = updatedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.draftText = try c.decodeIfPresent(String.self, forKey: .draftText) ?? ""
        self.draftAttachments = try c.decodeIfPresent([AppleCanonicalJSONValue].self, forKey: .draftAttachments) ?? []
        self.draftExperts = try c.decodeIfPresent([AppleCanonicalJSONValue].self, forKey: .draftExperts) ?? []
        self.permissionProfile = try c.decodeIfPresent(String.self, forKey: .permissionProfile) ?? "cautious"
        self.planMode = try c.decodeIfPresent(Bool.self, forKey: .planMode) ?? false
        self.projectionCursor = try c.decodeIfPresent(UInt64.self, forKey: .projectionCursor) ?? 0
        self.modelOverride = try c.decodeIfPresent(String.self, forKey: .modelOverride)
        self.activeToolsetIDs = try c.decodeIfPresent([String].self, forKey: .activeToolsetIDs) ?? []
        self.reasoningEffort = try c.decodeIfPresent(String.self, forKey: .reasoningEffort)
        self.updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated struct AppleConversationControlPatch: Encodable, Equatable, Sendable {
    var activeToolsetIDs: [String]?
    var draftText: String?
    var draftExperts: [AppleCanonicalJSONValue]?
    var permissionProfile: String?
    var planMode: Bool?
    var projectionCursor: UInt64?
    var modelOverride: String?
    var clearModelOverride: Bool
    var reasoningEffort: String?
    var clearReasoningEffort: Bool

    enum CodingKeys: String, CodingKey {
        case draftText = "draft_text"
        case draftExperts = "draft_experts"
        case permissionProfile = "permission_profile"
        case planMode = "plan_mode"
        case projectionCursor = "projection_cursor"
        case modelOverride = "model_override"
        case reasoningEffort = "reasoning_effort"
        case activeToolsetIDs = "active_toolset_ids"
    }

    init(
        draftText: String? = nil,
        draftExperts: [AppleCanonicalJSONValue]? = nil,
        permissionProfile: String? = nil,
        planMode: Bool? = nil,
        projectionCursor: UInt64? = nil,
        modelOverride: String? = nil,
        clearModelOverride: Bool = false,
        reasoningEffort: String? = nil,
        clearReasoningEffort: Bool = false,
        activeToolsetIDs: [String]? = nil
    ) {
        self.draftText = draftText
        self.draftExperts = draftExperts
        self.permissionProfile = permissionProfile
        self.planMode = planMode
        self.projectionCursor = projectionCursor
        self.modelOverride = modelOverride
        self.clearModelOverride = clearModelOverride
        self.reasoningEffort = reasoningEffort
        self.activeToolsetIDs = activeToolsetIDs
        self.clearReasoningEffort = clearReasoningEffort
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encodeIfPresent(activeToolsetIDs, forKey: .activeToolsetIDs)
        try container.encodeIfPresent(draftText, forKey: .draftText)
        try container.encodeIfPresent(draftExperts, forKey: .draftExperts)
        try container.encodeIfPresent(permissionProfile, forKey: .permissionProfile)
        try container.encodeIfPresent(planMode, forKey: .planMode)
        try container.encodeIfPresent(projectionCursor, forKey: .projectionCursor)
        if clearModelOverride {
            try container.encodeNil(forKey: .modelOverride)
        } else {
            try container.encodeIfPresent(modelOverride, forKey: .modelOverride)
        }
        if clearReasoningEffort {
            try container.encodeNil(forKey: .reasoningEffort)
        } else {
            try container.encodeIfPresent(reasoningEffort, forKey: .reasoningEffort)
        }
    }
}

nonisolated struct AppleRuntimePendingInteraction: Codable, Equatable, Identifiable, Sendable {
    let kind: String
    let requestID: String
    let conversationID: String
    let runId: String?
    let toolName: String?
    let targetKey: String?
    let reason: String?
    let arguments: AppleCanonicalJSONValue?
    let riskLevel: String?
    let allowSessionGrant: Bool?
    let targetPreview: String?
    let suggestedPrefix: String?
    let question: String?
    let options: [String]?
    let capability: String?
    let clientId: String?
    let createdAtMs: Int64?
    let expiresAtMs: Int64?

    var id: String { requestID }

    enum CodingKeys: String, CodingKey {
        case kind
        case requestID = "request_id"
        case conversationID = "conversation_id"
        case runId = "run_id"
        case toolName = "tool_name"
        case targetKey = "target_key"
        case reason
        case arguments
        case riskLevel = "risk_level"
        case allowSessionGrant = "allow_session_grant"
        case targetPreview = "target_preview"
        case suggestedPrefix = "suggested_prefix"
        case question
        case options
        case capability
        case clientId = "client_id"
        case createdAtMs = "created_at_ms"
        case expiresAtMs = "expires_at_ms"
    }
}

nonisolated struct AppleLiveTurnStageEvent: Codable, Equatable, Sendable {
    let stage: String
    let startedAtMs: Int64
    let updatedAtMs: Int64?
    let finishedAtMs: Int64?
    let stepCount: UInt32
    let target: String?

    enum CodingKeys: String, CodingKey {
        case stage
        case startedAtMs = "started_at_ms"
        case updatedAtMs = "updated_at_ms"
        case finishedAtMs = "finished_at_ms"
        case count
        case stepCount = "step_count"
        case target
    }

    init(
        stage: String,
        startedAtMs: Int64 = 0,
        updatedAtMs: Int64? = nil,
        finishedAtMs: Int64? = nil,
        stepCount: UInt32 = 0,
        target: String? = nil
    ) {
        self.stage = stage
        self.startedAtMs = startedAtMs
        self.updatedAtMs = updatedAtMs ?? finishedAtMs
        self.finishedAtMs = finishedAtMs ?? updatedAtMs
        self.stepCount = stepCount
        self.target = target
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.stage = try c.decodeIfPresent(String.self, forKey: .stage) ?? ""
        self.startedAtMs = try c.decodeIfPresent(Int64.self, forKey: .startedAtMs) ?? 0
        let decodedUpdated = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs)
        let decodedFinished = try c.decodeIfPresent(Int64.self, forKey: .finishedAtMs)
        self.updatedAtMs = decodedUpdated ?? decodedFinished
        self.finishedAtMs = decodedFinished ?? decodedUpdated
        self.stepCount = try c.decodeIfPresent(UInt32.self, forKey: .count)
            ?? (try c.decodeIfPresent(UInt32.self, forKey: .stepCount))
            ?? 0
        self.target = try c.decodeIfPresent(String.self, forKey: .target)
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(stage, forKey: .stage)
        try c.encode(startedAtMs, forKey: .startedAtMs)
        try c.encodeIfPresent(updatedAtMs, forKey: .updatedAtMs)
        try c.encodeIfPresent(finishedAtMs, forKey: .finishedAtMs)
        try c.encode(stepCount, forKey: .count)
        try c.encodeIfPresent(target, forKey: .target)
    }
}

nonisolated struct AppleLiveTurnToolCall: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let name: String
    let arguments: AppleCanonicalJSONValue?
    let status: String
    let isError: Bool?
    let stage: String?
    let target: String?
    let summary: String?
    let startedAtMs: Int64?
    let finishedAtMs: Int64?

    enum CodingKeys: String, CodingKey {
        case id
        case toolCallID = "tool_call_id"
        case callID = "call_id"
        case name
        case toolName = "tool_name"
        case capabilityID = "capability_id"
        case arguments
        case status
        case state
        case isError = "is_error"
        case stage
        case target
        case title
        case summary
        case startedAtMs = "started_at_ms"
        case finishedAtMs = "finished_at_ms"
    }

    init(
        id: String,
        name: String,
        arguments: AppleCanonicalJSONValue? = nil,
        status: String = "running",
        isError: Bool? = nil,
        stage: String? = nil,
        target: String? = nil,
        summary: String? = nil,
        startedAtMs: Int64? = nil,
        finishedAtMs: Int64? = nil
    ) {
        self.id = id
        self.name = name
        self.arguments = arguments
        self.status = status
        self.isError = isError
        self.stage = stage
        self.target = target
        self.summary = summary
        self.startedAtMs = startedAtMs
        self.finishedAtMs = finishedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try c.decodeIfPresent(String.self, forKey: .id)
            ?? (try c.decodeIfPresent(String.self, forKey: .toolCallID))
            ?? (try c.decodeIfPresent(String.self, forKey: .callID))
            ?? UUID().uuidString
        self.name = try c.decodeIfPresent(String.self, forKey: .name)
            ?? (try c.decodeIfPresent(String.self, forKey: .toolName))
            ?? (try c.decodeIfPresent(String.self, forKey: .capabilityID))
            ?? ""
        self.arguments = try c.decodeIfPresent(AppleCanonicalJSONValue.self, forKey: .arguments)
        self.status = try c.decodeIfPresent(String.self, forKey: .status)
            ?? (try c.decodeIfPresent(String.self, forKey: .state))
            ?? "running"
        self.isError = try c.decodeIfPresent(Bool.self, forKey: .isError)
        self.stage = try c.decodeIfPresent(String.self, forKey: .stage)
        self.target = try c.decodeIfPresent(String.self, forKey: .target)
            ?? (try c.decodeIfPresent(String.self, forKey: .title))
        self.summary = try c.decodeIfPresent(String.self, forKey: .summary)
        self.startedAtMs = try c.decodeIfPresent(Int64.self, forKey: .startedAtMs)
        self.finishedAtMs = try c.decodeIfPresent(Int64.self, forKey: .finishedAtMs)
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(name, forKey: .name)
        try c.encodeIfPresent(arguments, forKey: .arguments)
        try c.encode(status, forKey: .status)
        try c.encodeIfPresent(isError, forKey: .isError)
        try c.encodeIfPresent(stage, forKey: .stage)
        try c.encodeIfPresent(target, forKey: .target)
        try c.encodeIfPresent(summary, forKey: .summary)
        try c.encodeIfPresent(startedAtMs, forKey: .startedAtMs)
        try c.encodeIfPresent(finishedAtMs, forKey: .finishedAtMs)
    }
}

nonisolated struct AppleLiveTurnUsage: Codable, Equatable, Sendable {
    let inputTokens: UInt64
    let outputTokens: UInt64
    let cacheReadTokens: UInt64
    let cacheWriteTokens: UInt64
    let reasoningTokens: UInt64
    let usageReported: Bool

    enum CodingKeys: String, CodingKey {
        case inputTokens = "input_tokens"
        case outputTokens = "output_tokens"
        case cacheReadTokens = "cache_read_tokens"
        case cacheWriteTokens = "cache_write_tokens"
        case reasoningTokens = "reasoning_tokens"
        case usageReported = "usage_reported"
    }

    init(
        inputTokens: UInt64 = 0,
        outputTokens: UInt64 = 0,
        cacheReadTokens: UInt64 = 0,
        cacheWriteTokens: UInt64 = 0,
        reasoningTokens: UInt64 = 0,
        usageReported: Bool = false
    ) {
        self.inputTokens = inputTokens
        self.outputTokens = outputTokens
        self.cacheReadTokens = cacheReadTokens
        self.cacheWriteTokens = cacheWriteTokens
        self.reasoningTokens = reasoningTokens
        self.usageReported = usageReported
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.inputTokens = try c.decodeIfPresent(UInt64.self, forKey: .inputTokens) ?? 0
        self.outputTokens = try c.decodeIfPresent(UInt64.self, forKey: .outputTokens) ?? 0
        self.cacheReadTokens = try c.decodeIfPresent(UInt64.self, forKey: .cacheReadTokens) ?? 0
        self.cacheWriteTokens = try c.decodeIfPresent(UInt64.self, forKey: .cacheWriteTokens) ?? 0
        self.reasoningTokens = try c.decodeIfPresent(UInt64.self, forKey: .reasoningTokens) ?? 0
        self.usageReported = try c.decodeIfPresent(Bool.self, forKey: .usageReported) ?? false
    }
}

nonisolated struct AppleLiveTurnSnapshot: Codable, Equatable, Sendable {
    let runID: String
    let model: String
    let executionBackend: String?
    let resolvedModel: String?
    let reasoningEffort: String?
    let replyAttribution: AppleReplyAttribution?
    let text: String
    let reasoning: String
    let stage: String?
    let stageDetail: String?
    let compactionNotice: String?
    let usage: AppleLiveTurnUsage?
    let uiSurfaces: [AppleCanonicalJSONValue]?
    let expertReplies: [AppleCanonicalJSONValue]?
    let stepCount: UInt32
    let stageTimeline: [AppleLiveTurnStageEvent]
    let toolCalls: [AppleLiveTurnToolCall]
    let startedAtMs: Int64
    let updatedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case runID = "run_id"
        case model
        case executionBackend = "execution_backend"
        case resolvedModel = "resolved_model"
        case reasoningEffort = "reasoning_effort"
        case replyAttribution = "reply_attribution"
        case text
        case reasoning
        case stage
        case stageDetail = "stage_detail"
        case compactionNotice = "compaction_notice"
        case usage
        case uiSurfaces = "ui_surfaces"
        case expertReplies = "expert_replies"
        case stepCount = "step_count"
        case stageTimeline = "stage_timeline"
        case toolCalls = "tool_calls"
        case startedAtMs = "started_at_ms"
        case updatedAtMs = "updated_at_ms"
    }

    init(
        runID: String,
        model: String,
        executionBackend: String? = nil,
        resolvedModel: String? = nil,
        reasoningEffort: String? = nil,
        replyAttribution: AppleReplyAttribution? = nil,
        text: String,
        reasoning: String,
        stage: String? = nil,
        stageDetail: String? = nil,
        compactionNotice: String? = nil,
        usage: AppleLiveTurnUsage? = nil,
        uiSurfaces: [AppleCanonicalJSONValue]? = nil,
        expertReplies: [AppleCanonicalJSONValue]? = nil,
        stepCount: UInt32 = 0,
        stageTimeline: [AppleLiveTurnStageEvent] = [],
        toolCalls: [AppleLiveTurnToolCall] = [],
        startedAtMs: Int64,
        updatedAtMs: Int64
    ) {
        self.runID = runID
        self.model = model
        self.executionBackend = executionBackend
        self.resolvedModel = resolvedModel
        self.reasoningEffort = reasoningEffort
        self.replyAttribution = replyAttribution
        self.text = text
        self.reasoning = reasoning
        self.stage = stage
        self.stageDetail = stageDetail
        self.compactionNotice = compactionNotice
        self.usage = usage
        self.uiSurfaces = uiSurfaces
        self.expertReplies = expertReplies
        self.stepCount = stepCount
        self.stageTimeline = stageTimeline
        self.toolCalls = toolCalls
        self.startedAtMs = startedAtMs
        self.updatedAtMs = updatedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.runID = try c.decode(String.self, forKey: .runID)
        self.model = try c.decodeIfPresent(String.self, forKey: .model) ?? ""
        self.executionBackend = try c.decodeIfPresent(String.self, forKey: .executionBackend)
        self.resolvedModel = try c.decodeIfPresent(String.self, forKey: .resolvedModel)
        self.reasoningEffort = try c.decodeIfPresent(String.self, forKey: .reasoningEffort)
        self.replyAttribution = try c.decodeIfPresent(AppleReplyAttribution.self, forKey: .replyAttribution)
        self.text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        self.reasoning = try c.decodeIfPresent(String.self, forKey: .reasoning) ?? ""
        self.stage = try c.decodeIfPresent(String.self, forKey: .stage)
        self.stageDetail = try c.decodeIfPresent(String.self, forKey: .stageDetail)
        self.compactionNotice = try c.decodeIfPresent(String.self, forKey: .compactionNotice)
        self.usage = try c.decodeIfPresent(AppleLiveTurnUsage.self, forKey: .usage)
        self.uiSurfaces = try c.decodeIfPresent([AppleCanonicalJSONValue].self, forKey: .uiSurfaces)
        self.expertReplies = try c.decodeIfPresent([AppleCanonicalJSONValue].self, forKey: .expertReplies)
        self.stepCount = try c.decodeIfPresent(UInt32.self, forKey: .stepCount) ?? 0
        self.stageTimeline = try c.decodeIfPresent([AppleLiveTurnStageEvent].self, forKey: .stageTimeline) ?? []
        self.toolCalls = try c.decodeIfPresent([AppleLiveTurnToolCall].self, forKey: .toolCalls) ?? []
        self.startedAtMs = try c.decodeIfPresent(Int64.self, forKey: .startedAtMs) ?? 0
        self.updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated public struct AppleBackgroundTaskSummary: Codable, Equatable, Identifiable, Sendable {
    public let id: String
    public let title: String
    public let role: String
    public let status: String
    public let kind: String
    public let summary: String?
    public let activeTool: String?
    public let steps: UInt32
    public let parentTaskId: String?
    public let childSessionId: String?
    public let worktreePath: String?
    public let branch: String?
    public let executionBackend: String?
    public let resolvedModel: String?
    public let reasoningEffort: String?
    public let updatedAtMs: Int64

    public var routingPillText: String? {
        appleTaskRoutingPillText(executionBackend: executionBackend, resolvedModel: resolvedModel)
    }

    enum CodingKeys: String, CodingKey {
        case id
        case title
        case role
        case status
        case kind
        case summary
        case activeTool = "active_tool"
        case steps
        case parentTaskId = "parent_task_id"
        case childSessionId = "child_session_id"
        case worktreePath = "worktree_path"
        case branch
        case executionBackend = "execution_backend"
        case resolvedModel = "resolved_model"
        case reasoningEffort = "reasoning_effort"
        case updatedAtMs = "updated_at_ms"
    }

    public init(
        id: String,
        title: String,
        role: String,
        status: String,
        kind: String,
        summary: String? = nil,
        activeTool: String? = nil,
        steps: UInt32 = 0,
        parentTaskId: String? = nil,
        childSessionId: String? = nil,
        worktreePath: String? = nil,
        branch: String? = nil,
        executionBackend: String? = nil,
        resolvedModel: String? = nil,
        reasoningEffort: String? = nil,
        updatedAtMs: Int64 = 0
    ) {
        self.id = id
        self.title = title
        self.role = role
        self.status = status
        self.kind = kind
        self.summary = summary
        self.activeTool = activeTool
        self.steps = steps
        self.parentTaskId = parentTaskId
        self.childSessionId = childSessionId
        self.worktreePath = worktreePath
        self.branch = branch
        self.executionBackend = executionBackend
        self.resolvedModel = resolvedModel
        self.reasoningEffort = reasoningEffort
        self.updatedAtMs = updatedAtMs
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try c.decode(String.self, forKey: .id)
        self.title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        self.role = try c.decodeIfPresent(String.self, forKey: .role) ?? ""
        self.status = try c.decodeIfPresent(String.self, forKey: .status) ?? ""
        self.kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? ""
        self.summary = try c.decodeIfPresent(String.self, forKey: .summary)
        self.activeTool = try c.decodeIfPresent(String.self, forKey: .activeTool)
        self.steps = try c.decodeIfPresent(UInt32.self, forKey: .steps) ?? 0
        self.parentTaskId = try c.decodeIfPresent(String.self, forKey: .parentTaskId)
        self.childSessionId = try c.decodeIfPresent(String.self, forKey: .childSessionId)
        self.worktreePath = try c.decodeIfPresent(String.self, forKey: .worktreePath)
        self.branch = try c.decodeIfPresent(String.self, forKey: .branch)
        self.executionBackend = try c.decodeIfPresent(String.self, forKey: .executionBackend)
        self.resolvedModel = try c.decodeIfPresent(String.self, forKey: .resolvedModel)
        self.reasoningEffort = try c.decodeIfPresent(String.self, forKey: .reasoningEffort)
        self.updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated struct AppleQueuedMessageItem: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let content: String
    let mode: String
    let createdAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case id
        case content
        case mode
        case createdAtMs = "created_at_ms"
    }

    init(id: String, content: String, mode: String = "queue", createdAtMs: Int64 = 0) {
        self.id = id
        self.content = content
        self.mode = mode
        self.createdAtMs = createdAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try c.decode(String.self, forKey: .id)
        self.content = try c.decodeIfPresent(String.self, forKey: .content) ?? ""
        self.mode = try c.decodeIfPresent(String.self, forKey: .mode) ?? "queue"
        self.createdAtMs = try c.decodeIfPresent(Int64.self, forKey: .createdAtMs) ?? 0
    }
}

nonisolated struct AppleConversationQueueResponse: Decodable, Sendable {
    let item: AppleQueuedMessageItem?
    let queuedMessages: [AppleQueuedMessageItem]
    let cancelledActiveRun: Bool

    enum CodingKeys: String, CodingKey {
        case item
        case queuedMessages = "queued_messages"
        case cancelledActive = "cancelled_active"
        case cancelledActiveRun = "cancelled_active_run"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.item = try c.decodeIfPresent(AppleQueuedMessageItem.self, forKey: .item)
        self.queuedMessages = try c.decodeIfPresent([AppleQueuedMessageItem].self, forKey: .queuedMessages) ?? []
        self.cancelledActiveRun = try c.decodeIfPresent(Bool.self, forKey: .cancelledActive)
            ?? (try c.decodeIfPresent(Bool.self, forKey: .cancelledActiveRun))
            ?? false
    }
}

enum AppleQueueCopy {
    private static var langCode: String {
        let preferred = Locale.preferredLanguages.first?.lowercased() ?? "en"
        if preferred.hasPrefix("zh-hant") || preferred.hasPrefix("zh-tw") || preferred.hasPrefix("zh-hk") || preferred.hasPrefix("zh-mo") {
            return "zh-Hant"
        }
        if preferred.hasPrefix("zh") { return "zh-Hans" }
        if preferred.hasPrefix("ja") { return "ja" }
        if preferred.hasPrefix("ko") { return "ko" }
        if preferred.hasPrefix("de") { return "de" }
        if preferred.hasPrefix("es") { return "es" }
        if preferred.hasPrefix("fr") { return "fr" }
        if preferred.hasPrefix("ru") { return "ru" }
        return "en"
    }

    static func queuedHeader(count: Int) -> String {
        switch langCode {
        case "zh-Hans": return "待处理队列 · \(count)"
        case "zh-Hant": return "待處理佇列 · \(count)"
        case "ja": return "待機キュー · \(count)"
        case "ko": return "대기열 · \(count)"
        case "de": return "Warteschlange · \(count)"
        case "es": return "En cola · \(count)"
        case "fr": return "File d’attente · \(count)"
        case "ru": return "Очередь · \(count)"
        default: return "Queued · \(count)"
        }
    }

    static var queueSend: String {
        switch langCode {
        case "zh-Hans": return "加入队列"
        case "zh-Hant": return "加入佇列"
        case "ja": return "キューに追加"
        case "ko": return "대기열에 추가"
        case "de": return "In Warteschlange"
        case "es": return "Añadir a la cola"
        case "fr": return "Mettre en file"
        case "ru": return "В очередь"
        default: return "Queue message"
        }
    }

    static var steerNow: String {
        switch langCode {
        case "zh-Hans": return "立即处理"
        case "zh-Hant": return "立即處理"
        case "ja": return "今すぐ処理"
        case "ko": return "즉시 처리"
        case "de": return "Sofort senden"
        case "es": return "Enviar ahora"
        case "fr": return "Traiter maintenant"
        case "ru": return "Сразу обработать"
        default: return "Send now"
        }
    }

    static var queueRemove: String {
        switch langCode {
        case "zh-Hans": return "移出队列"
        case "zh-Hant": return "移出佇列"
        case "ja": return "キューから削除"
        case "ko": return "대기열에서 제거"
        case "de": return "Aus Warteschlange entfernen"
        case "es": return "Quitar de la cola"
        case "fr": return "Retirer de la file"
        case "ru": return "Убрать из очереди"
        default: return "Remove from queue"
        }
    }
}

nonisolated struct AppleConversationRuntimeSnapshot: Codable, Equatable, Sendable {
    let schemaVersion: UInt32
    let conversationID: String
    let revision: UInt64
    let phase: AppleConversationPhase
    let activeRunID: String?
    let liveTurn: AppleLiveTurnSnapshot?
    let pendingInteractions: [AppleRuntimePendingInteraction]
    let queuedMessages: [AppleQueuedMessageItem]
    let control: AppleConversationControlState
    public var backgroundTasks: [AppleBackgroundTaskSummary]
    let lastError: String?
    public var lastErrorDetail: AppleCanonicalError?
    let updatedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case conversationID = "conversation_id"
        case revision
        case phase
        case activeRunID = "active_run_id"
        case liveTurn = "live_turn"
        case pendingInteractions = "pending_interactions"
        case queuedMessages = "queued_messages"
        case control
        case backgroundTasks = "background_tasks"
        case lastError = "last_error"
        case lastErrorDetail = "last_error_detail"
        case updatedAtMs = "updated_at_ms"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.schemaVersion = try c.decodeIfPresent(UInt32.self, forKey: .schemaVersion) ?? 1
        self.conversationID = try c.decode(String.self, forKey: .conversationID)
        self.revision = try c.decodeIfPresent(UInt64.self, forKey: .revision) ?? 0
        self.phase = try c.decodeIfPresent(AppleConversationPhase.self, forKey: .phase) ?? .idle
        self.activeRunID = try c.decodeIfPresent(String.self, forKey: .activeRunID)
        self.liveTurn = try c.decodeIfPresent(AppleLiveTurnSnapshot.self, forKey: .liveTurn)
        self.pendingInteractions = try c.decodeIfPresent([AppleRuntimePendingInteraction].self, forKey: .pendingInteractions) ?? []
        self.queuedMessages = try c.decodeIfPresent([AppleQueuedMessageItem].self, forKey: .queuedMessages) ?? []
        self.control = try c.decodeIfPresent(AppleConversationControlState.self, forKey: .control) ?? AppleConversationControlState()
        self.backgroundTasks = try c.decodeIfPresent([AppleBackgroundTaskSummary].self, forKey: .backgroundTasks) ?? []
        self.lastError = try c.decodeIfPresent(String.self, forKey: .lastError)
        self.lastErrorDetail = try c.decodeIfPresent(AppleCanonicalError.self, forKey: .lastErrorDetail)
        self.updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }

    /// FIFO-ordered pending permission approvals owned by this conversation.
    var pendingApprovals: [AppleRuntimePendingInteraction] {
        pendingInteractions.filter { $0.kind == "approval" }
    }

    /// FIFO-ordered pending user questions owned by this conversation.
    var pendingQuestions: [AppleRuntimePendingInteraction] {
        pendingInteractions.filter { $0.kind == "user_question" }
    }

    /// FIFO-ordered pending device-tool requests owned by this conversation.
    var pendingDeviceTools: [AppleRuntimePendingInteraction] {
        pendingInteractions.filter { $0.kind == "device_tool" }
    }
}

/// Older Hosts publish display rows without a parent turn or a result receipt.
nonisolated struct AppleHostTaskListItem: Decodable, Equatable, Sendable {
    let id: String
    let title: String
    let kind: String
    let status: String
    let role: String?
    let summary: String?
    let parent_task_id: String?
    let child_session_id: String?
    let execution_backend: String?
    let resolved_model: String?
    let reasoning_effort: String?

    var routingPillText: String? {
        appleTaskRoutingPillText(executionBackend: execution_backend, resolvedModel: resolved_model)
    }

    static func decode(_ object: [String: Any], conversationID: String) throws -> [Self]? {
        guard let rows = object["tasks"] as? [Any] else { return nil }
        guard object["session_id"] as? String == conversationID,
              object["format"].map({ $0 as? String == "task_list_v1" }) != false else {
            throw CocoaError(.coderReadCorrupt)
        }
        let items = try JSONDecoder().decode([Self].self, from: JSONSerialization.data(withJSONObject: rows))
        var idsByKind = [String: Set<String>]()
        for item in items {
            guard !item.id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  idsByKind[item.kind, default: []].insert(item.id).inserted else { throw CocoaError(.coderReadCorrupt) }
        }
        return items
    }
}

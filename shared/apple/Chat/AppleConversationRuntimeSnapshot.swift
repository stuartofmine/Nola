// SPDX-License-Identifier: AGPL-3.0-only
// Shared Swift representation of Rust `nola_engine::ConversationSnapshot` and
// `ConversationControlState` (`schema_version = 1`) for macOS and iOS thin clients.

import Foundation

nonisolated enum AppleConversationPhase: String, Codable, Equatable, Sendable {
    case idle, running, cancelling, failed, waitingInteraction = "waiting_interaction"
    init(from decoder: Decoder) throws { self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .idle }
}

nonisolated struct AppleConversationControlState: Codable, Equatable, Sendable {
    var draftText: String; var draftAttachments: [AppleCanonicalJSONValue] = []; var draftExperts: [AppleCanonicalJSONValue] = []
    var permissionProfile: String; var planMode: Bool; var projectionCursor: UInt64
    var modelOverride, reasoningEffort: String?; var activeToolsetIDs: [String] = []; var updatedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case draftText = "draft_text", draftAttachments = "draft_attachments", draftExperts = "draft_experts"
        case permissionProfile = "permission_profile", planMode = "plan_mode", projectionCursor = "projection_cursor"
        case modelOverride = "model_override", reasoningEffort = "reasoning_effort", activeToolsetIDs = "active_toolset_ids", updatedAtMs = "updated_at_ms"
    }

    init(draftText: String = "", draftAttachments: [AppleCanonicalJSONValue] = [], draftExperts: [AppleCanonicalJSONValue] = [],
         permissionProfile: String = "workspace_auto", planMode: Bool = false, projectionCursor: UInt64 = 0, modelOverride: String? = nil,
         reasoningEffort: String? = nil, activeToolsetIDs: [String] = [], updatedAtMs: Int64 = 0) {
        self.draftText = draftText; self.draftAttachments = draftAttachments; self.draftExperts = draftExperts
        self.permissionProfile = permissionProfile; self.planMode = planMode; self.projectionCursor = projectionCursor
        self.modelOverride = modelOverride; self.reasoningEffort = reasoningEffort; self.activeToolsetIDs = activeToolsetIDs; self.updatedAtMs = updatedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        draftText = try c.decodeIfPresent(String.self, forKey: .draftText) ?? ""
        draftAttachments = try c.decodeIfPresent([AppleCanonicalJSONValue].self, forKey: .draftAttachments) ?? []
        draftExperts = try c.decodeIfPresent([AppleCanonicalJSONValue].self, forKey: .draftExperts) ?? []
        permissionProfile = try c.decodeIfPresent(String.self, forKey: .permissionProfile) ?? "workspace_auto"
        planMode = try c.decodeIfPresent(Bool.self, forKey: .planMode) ?? false
        projectionCursor = try c.decodeIfPresent(UInt64.self, forKey: .projectionCursor) ?? 0
        modelOverride = try c.decodeIfPresent(String.self, forKey: .modelOverride)
        activeToolsetIDs = try c.decodeIfPresent([String].self, forKey: .activeToolsetIDs) ?? []
        reasoningEffort = try c.decodeIfPresent(String.self, forKey: .reasoningEffort)
        updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated struct AppleConversationControlPatch: Encodable, Equatable, Sendable {
    var activeToolsetIDs: [String]?; var draftText: String?; var draftExperts: [AppleCanonicalJSONValue]?
    var permissionProfile: String?; var planMode: Bool?; var projectionCursor: UInt64?
    var modelOverride: String?; var clearModelOverride: Bool; var reasoningEffort: String?; var clearReasoningEffort: Bool
    var executionBackend: String?

    enum CodingKeys: String, CodingKey {
        case draftText = "draft_text", draftExperts = "draft_experts", permissionProfile = "permission_profile"
        case planMode = "plan_mode", projectionCursor = "projection_cursor", modelOverride = "model_override"
        case reasoningEffort = "reasoning_effort", activeToolsetIDs = "active_toolset_ids"
        case executionBackend = "execution_backend"
    }

    init(draftText: String? = nil, draftExperts: [AppleCanonicalJSONValue]? = nil, permissionProfile: String? = nil,
         planMode: Bool? = nil, projectionCursor: UInt64? = nil, modelOverride: String? = nil, clearModelOverride: Bool = false,
         reasoningEffort: String? = nil, clearReasoningEffort: Bool = false, activeToolsetIDs: [String]? = nil,
         executionBackend: String? = nil) {
        self.draftText = draftText; self.draftExperts = draftExperts; self.permissionProfile = permissionProfile
        self.planMode = planMode; self.projectionCursor = projectionCursor; self.modelOverride = modelOverride
        self.clearModelOverride = clearModelOverride; self.reasoningEffort = reasoningEffort; self.activeToolsetIDs = activeToolsetIDs
        self.clearReasoningEffort = clearReasoningEffort; self.executionBackend = executionBackend
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encodeIfPresent(activeToolsetIDs, forKey: .activeToolsetIDs); try c.encodeIfPresent(draftText, forKey: .draftText)
        try c.encodeIfPresent(draftExperts, forKey: .draftExperts); try c.encodeIfPresent(permissionProfile, forKey: .permissionProfile)
        try c.encodeIfPresent(planMode, forKey: .planMode); try c.encodeIfPresent(projectionCursor, forKey: .projectionCursor)
        if clearModelOverride { try c.encodeNil(forKey: .modelOverride) } else { try c.encodeIfPresent(modelOverride, forKey: .modelOverride) }
        if clearReasoningEffort { try c.encodeNil(forKey: .reasoningEffort) } else { try c.encodeIfPresent(reasoningEffort, forKey: .reasoningEffort) }
        try c.encodeIfPresent(executionBackend, forKey: .executionBackend)
    }
}

nonisolated struct AppleRuntimePendingInteraction: Codable, Equatable, Identifiable, Sendable {
    let kind, requestID, conversationID: String; let runId, toolName, targetKey, reason, title, explanation: String?
    let arguments: AppleCanonicalJSONValue?; let riskLevel: String?; let allowSessionGrant: Bool?
    let targetPreview, suggestedPrefix, question: String?; let options: [String]?
    let capability, clientId: String?; let createdAtMs, expiresAtMs: Int64?
    var id: String { requestID }

    /// Snapshots contain Core's redacted review arguments. The short target
    /// can be truncated, and the internal target key is never display text.
    var approvalArgumentsText: String? {
        guard kind == "approval", let arguments, !arguments.journalIsNull else { return nil }
        if let text = arguments.journalString { return text.isEmpty ? nil : text }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(arguments) else { return nil }
        return String(decoding: data, as: UTF8.self)
    }

    enum CodingKeys: String, CodingKey {
        case kind, reason, title, explanation, arguments, question, options, capability
        case requestID = "request_id", conversationID = "conversation_id", runId = "run_id", toolName = "tool_name"
        case targetKey = "target_key", riskLevel = "risk_level", allowSessionGrant = "allow_session_grant"
        case targetPreview = "target_preview", suggestedPrefix = "suggested_prefix", clientId = "client_id"
        case createdAtMs = "created_at_ms", expiresAtMs = "expires_at_ms"
    }
}

nonisolated struct AppleLiveTurnStageEvent: Codable, Equatable, Sendable {
    let stage: String; let startedAtMs: Int64; let updatedAtMs, finishedAtMs: Int64?; let stepCount: UInt32; let target: String?
    enum CodingKeys: String, CodingKey {
        case stage, count, target, startedAtMs = "started_at_ms", updatedAtMs = "updated_at_ms", finishedAtMs = "finished_at_ms", stepCount = "step_count"
    }
    init(stage: String, startedAtMs: Int64 = 0, updatedAtMs: Int64? = nil, finishedAtMs: Int64? = nil, stepCount: UInt32 = 0, target: String? = nil) {
        self.stage = stage; self.startedAtMs = startedAtMs; self.updatedAtMs = updatedAtMs ?? finishedAtMs
        self.finishedAtMs = finishedAtMs ?? updatedAtMs; self.stepCount = stepCount; self.target = target
    }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        stage = try c.decodeIfPresent(String.self, forKey: .stage) ?? ""; startedAtMs = try c.decodeIfPresent(Int64.self, forKey: .startedAtMs) ?? 0
        let u = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs), f = try c.decodeIfPresent(Int64.self, forKey: .finishedAtMs)
        updatedAtMs = u ?? f; finishedAtMs = f ?? u
        stepCount = try c.decodeIfPresent(UInt32.self, forKey: .count) ?? (try c.decodeIfPresent(UInt32.self, forKey: .stepCount)) ?? 0
        target = try c.decodeIfPresent(String.self, forKey: .target)
    }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(stage, forKey: .stage); try c.encode(startedAtMs, forKey: .startedAtMs)
        try c.encodeIfPresent(updatedAtMs, forKey: .updatedAtMs); try c.encodeIfPresent(finishedAtMs, forKey: .finishedAtMs)
        try c.encode(stepCount, forKey: .count); try c.encodeIfPresent(target, forKey: .target)
    }
}

nonisolated struct AppleLiveTurnToolCall: Codable, Equatable, Identifiable, Sendable {
    let id, name, status: String; let arguments: AppleCanonicalJSONValue?; let isError: Bool?
    let cancelled: Bool
    var effectiveStatus: String { cancelled ? "cancelled" : status }
    let stage, target, summary: String?; let startedAtMs, finishedAtMs: Int64?
    enum CodingKeys: String, CodingKey {
        case id, name, arguments, status, state, stage, target, title, summary, cancelled
        case toolCallID = "tool_call_id", callID = "call_id", historyCallID = "callId"
        case toolName = "tool_name", capabilityID = "capability_id"
        case isError = "is_error", startedAtMs = "started_at_ms", finishedAtMs = "finished_at_ms"
    }
    init(id: String, name: String, arguments: AppleCanonicalJSONValue? = nil, status: String = "running", isError: Bool? = nil,
         stage: String? = nil, target: String? = nil, summary: String? = nil, startedAtMs: Int64? = nil, finishedAtMs: Int64? = nil,
         cancelled: Bool = false) {
        self.id = id; self.name = name; self.arguments = arguments; self.status = status; self.isError = isError
        self.cancelled = cancelled
        self.stage = stage; self.target = target; self.summary = summary; self.startedAtMs = startedAtMs; self.finishedAtMs = finishedAtMs
    }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let canonicalID = try c.decodeIfPresent(String.self, forKey: .id)
            ?? c.decodeIfPresent(String.self, forKey: .toolCallID)
        id = try canonicalID ?? c.decodeIfPresent(String.self, forKey: .callID)
            ?? c.decodeIfPresent(String.self, forKey: .historyCallID) ?? UUID().uuidString
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? (try c.decodeIfPresent(String.self, forKey: .toolName)) ?? (try c.decodeIfPresent(String.self, forKey: .capabilityID)) ?? ""
        arguments = try c.decodeIfPresent(AppleCanonicalJSONValue.self, forKey: .arguments)
        status = try c.decodeIfPresent(String.self, forKey: .status) ?? (try c.decodeIfPresent(String.self, forKey: .state)) ?? "running"
        cancelled = try c.decodeIfPresent(Bool.self, forKey: .cancelled) ?? false
        isError = try c.decodeIfPresent(Bool.self, forKey: .isError); stage = try c.decodeIfPresent(String.self, forKey: .stage)
        target = try c.decodeIfPresent(String.self, forKey: .target) ?? (try c.decodeIfPresent(String.self, forKey: .title))
        summary = try c.decodeIfPresent(String.self, forKey: .summary)
        startedAtMs = try c.decodeIfPresent(Int64.self, forKey: .startedAtMs); finishedAtMs = try c.decodeIfPresent(Int64.self, forKey: .finishedAtMs)
    }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id); try c.encode(name, forKey: .name); try c.encodeIfPresent(arguments, forKey: .arguments)
        try c.encode(status, forKey: .status); try c.encodeIfPresent(isError, forKey: .isError); try c.encodeIfPresent(stage, forKey: .stage)
        if cancelled { try c.encode(true, forKey: .cancelled) }
        try c.encodeIfPresent(target, forKey: .target); try c.encodeIfPresent(summary, forKey: .summary)
        try c.encodeIfPresent(startedAtMs, forKey: .startedAtMs); try c.encodeIfPresent(finishedAtMs, forKey: .finishedAtMs)
    }
}

nonisolated struct AppleLiveTurnUsage: Codable, Equatable, Sendable {
    let inputTokens, outputTokens, cacheReadTokens, cacheWriteTokens, reasoningTokens: UInt64; let usageReported: Bool
    enum CodingKeys: String, CodingKey {
        case inputTokens = "input_tokens", outputTokens = "output_tokens", cacheReadTokens = "cache_read_tokens"
        case cacheWriteTokens = "cache_write_tokens", reasoningTokens = "reasoning_tokens", usageReported = "usage_reported"
    }
    init(inputTokens: UInt64 = 0, outputTokens: UInt64 = 0, cacheReadTokens: UInt64 = 0, cacheWriteTokens: UInt64 = 0, reasoningTokens: UInt64 = 0, usageReported: Bool = false) {
        self.inputTokens = inputTokens; self.outputTokens = outputTokens; self.cacheReadTokens = cacheReadTokens
        self.cacheWriteTokens = cacheWriteTokens; self.reasoningTokens = reasoningTokens; self.usageReported = usageReported
    }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        inputTokens = try c.decodeIfPresent(UInt64.self, forKey: .inputTokens) ?? 0; outputTokens = try c.decodeIfPresent(UInt64.self, forKey: .outputTokens) ?? 0
        cacheReadTokens = try c.decodeIfPresent(UInt64.self, forKey: .cacheReadTokens) ?? 0; cacheWriteTokens = try c.decodeIfPresent(UInt64.self, forKey: .cacheWriteTokens) ?? 0
        reasoningTokens = try c.decodeIfPresent(UInt64.self, forKey: .reasoningTokens) ?? 0; usageReported = try c.decodeIfPresent(Bool.self, forKey: .usageReported) ?? false
    }
}

/// UTF-16 offsets apply only to the accompanying, unmodified Core strings.
nonisolated struct AppleReplyProgress: Codable, Equatable, Sendable {
    let activeReasoningStartUTF16: Int?
    let textBeforeToolsUTF16: Int
    let lastTextStartUTF16: Int?

    enum CodingKeys: String, CodingKey {
        case activeReasoningStartUTF16 = "active_reasoning_start_utf16"
        case textBeforeToolsUTF16 = "text_before_tools_utf16"
        case lastTextStartUTF16 = "last_text_start_utf16"
    }

    private func boundary(_ offset: Int, in text: String) -> String.Index? {
        let units = text.utf16
        guard offset >= 0, let position = units.index(units.startIndex, offsetBy: offset, limitedBy: units.endIndex) else { return nil }
        return String.Index(position, within: text)
    }

    func activeReasoning(in reasoning: String) -> String? {
        guard let offset = activeReasoningStartUTF16, let index = boundary(offset, in: reasoning),
              reasoning[index...].contains(where: { !$0.isWhitespace }) else { return nil }
        return String(reasoning[index...])
    }

    /// A tool has run and no words have followed it yet.
    func betweenSteps(in text: String) -> Bool {
        guard textBeforeToolsUTF16 > 0, let tools = boundary(textBeforeToolsUTF16, in: text) else { return false }
        return !text[tools...].contains { !$0.isWhitespace }
    }

    /// The last words are the answer, also while a tool runs after them.
    func split(_ text: String) -> (progress: String, answer: String)? {
        guard textBeforeToolsUTF16 > 0, let tools = boundary(textBeforeToolsUTF16, in: text),
              let index = text[tools...].contains(where: { !$0.isWhitespace }) ? tools : boundary(lastTextStartUTF16 ?? 0, in: text),
              text[..<index].contains(where: { !$0.isWhitespace }) else { return nil }
        return (String(text[..<index]), String(text[index...]))
    }
}

nonisolated struct AppleLiveTurnSnapshot: Codable, Equatable, Sendable {
    let replyProgress: AppleReplyProgress?
    let runID, model: String; let executionBackend, resolvedModel, reasoningEffort: String?; let replyAttribution: AppleReplyAttribution?
    let text, reasoning: String; let stage, stageDetail, compactionNotice: String?; let usage: AppleLiveTurnUsage?
    let uiSurfaces, expertReplies: [AppleCanonicalJSONValue]?; let stepCount: UInt32
    let stageTimeline: [AppleLiveTurnStageEvent]; let toolCalls: [AppleLiveTurnToolCall]; let startedAtMs, updatedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case model, text, reasoning, stage, usage, runID = "run_id", executionBackend = "execution_backend"
        case replyProgress = "reply_progress"
        case resolvedModel = "resolved_model", reasoningEffort = "reasoning_effort", replyAttribution = "reply_attribution"
        case stageDetail = "stage_detail", compactionNotice = "compaction_notice", uiSurfaces = "ui_surfaces"
        case expertReplies = "expert_replies", stepCount = "step_count", stageTimeline = "stage_timeline"
        case toolCalls = "tool_calls", startedAtMs = "started_at_ms", updatedAtMs = "updated_at_ms"
    }

    init(runID: String, model: String, executionBackend: String? = nil, resolvedModel: String? = nil, reasoningEffort: String? = nil,
         replyAttribution: AppleReplyAttribution? = nil, text: String, reasoning: String, stage: String? = nil, stageDetail: String? = nil,
         compactionNotice: String? = nil, usage: AppleLiveTurnUsage? = nil, uiSurfaces: [AppleCanonicalJSONValue]? = nil,
         expertReplies: [AppleCanonicalJSONValue]? = nil, stepCount: UInt32 = 0, stageTimeline: [AppleLiveTurnStageEvent] = [],
         toolCalls: [AppleLiveTurnToolCall] = [], startedAtMs: Int64, updatedAtMs: Int64, replyProgress: AppleReplyProgress? = nil) {
        self.replyProgress = replyProgress
        self.runID = runID; self.model = model; self.executionBackend = executionBackend; self.resolvedModel = resolvedModel
        self.reasoningEffort = reasoningEffort; self.replyAttribution = replyAttribution; self.text = text; self.reasoning = reasoning
        self.stage = stage; self.stageDetail = stageDetail; self.compactionNotice = compactionNotice; self.usage = usage
        self.uiSurfaces = uiSurfaces; self.expertReplies = expertReplies; self.stepCount = stepCount
        self.stageTimeline = stageTimeline; self.toolCalls = toolCalls; self.startedAtMs = startedAtMs; self.updatedAtMs = updatedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        runID = try c.decode(String.self, forKey: .runID); model = try c.decodeIfPresent(String.self, forKey: .model) ?? ""
        executionBackend = try c.decodeIfPresent(String.self, forKey: .executionBackend); resolvedModel = try c.decodeIfPresent(String.self, forKey: .resolvedModel)
        reasoningEffort = try c.decodeIfPresent(String.self, forKey: .reasoningEffort); replyAttribution = try c.decodeIfPresent(AppleReplyAttribution.self, forKey: .replyAttribution)
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""; reasoning = try c.decodeIfPresent(String.self, forKey: .reasoning) ?? ""
        replyProgress = try c.decodeIfPresent(AppleReplyProgress.self, forKey: .replyProgress)
        stage = try c.decodeIfPresent(String.self, forKey: .stage); stageDetail = try c.decodeIfPresent(String.self, forKey: .stageDetail)
        compactionNotice = try c.decodeIfPresent(String.self, forKey: .compactionNotice); usage = try c.decodeIfPresent(AppleLiveTurnUsage.self, forKey: .usage)
        uiSurfaces = try c.decodeIfPresent([AppleCanonicalJSONValue].self, forKey: .uiSurfaces); expertReplies = try c.decodeIfPresent([AppleCanonicalJSONValue].self, forKey: .expertReplies)
        stepCount = try c.decodeIfPresent(UInt32.self, forKey: .stepCount) ?? 0
        stageTimeline = try c.decodeIfPresent([AppleLiveTurnStageEvent].self, forKey: .stageTimeline) ?? []
        toolCalls = try c.decodeIfPresent([AppleLiveTurnToolCall].self, forKey: .toolCalls) ?? []
        startedAtMs = try c.decodeIfPresent(Int64.self, forKey: .startedAtMs) ?? 0; updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated public struct AppleBackgroundTaskSummary: Codable, Equatable, Identifiable, Sendable {
    public let verifyCheckNumber: Int?
    public let assignment: AppleTaskAssignment?
    public let claimedByNodeID, modelSource: String?
    public let waitingForCoordinator: Bool
    public let id, title, role, status, kind: String; public let summary, activeTool: String?; public let steps: UInt32
    public let parentTaskId, childSessionId, worktreePath, branch, executionBackend, resolvedModel, reasoningEffort: String?
    public let updatedAtMs: Int64
    public var routingPillText: String? { appleTaskRoutingPillText(executionBackend: executionBackend, resolvedModel: resolvedModel) }

    enum CodingKeys: String, CodingKey {
        case verifyCheckNumber = "verify_check_number"
        case assignment, claimedByNodeID = "claimed_by_node_id", modelSource = "model_source"
        case waitingForCoordinator = "waiting_for_coordinator"
        case id, title, role, status, kind, summary, steps, branch, activeTool = "active_tool", parentTaskId = "parent_task_id"
        case childSessionId = "child_session_id", worktreePath = "worktree_path", executionBackend = "execution_backend"
        case resolvedModel = "resolved_model", reasoningEffort = "reasoning_effort", updatedAtMs = "updated_at_ms"
    }

    public init(id: String, title: String, role: String, status: String, kind: String, summary: String? = nil, activeTool: String? = nil,
                steps: UInt32 = 0, parentTaskId: String? = nil, childSessionId: String? = nil, worktreePath: String? = nil, branch: String? = nil,
                executionBackend: String? = nil, resolvedModel: String? = nil, reasoningEffort: String? = nil, updatedAtMs: Int64 = 0,
                waitingForCoordinator: Bool = false, verifyCheckNumber: Int? = nil,
                assignment: AppleTaskAssignment? = nil, claimedByNodeID: String? = nil, modelSource: String? = nil) {
        self.verifyCheckNumber = verifyCheckNumber
        self.assignment = assignment
        self.claimedByNodeID = claimedByNodeID
        self.modelSource = modelSource
        self.waitingForCoordinator = waitingForCoordinator
        self.id = id; self.title = title; self.role = role; self.status = status; self.kind = kind; self.summary = summary
        self.activeTool = activeTool; self.steps = steps; self.parentTaskId = parentTaskId; self.childSessionId = childSessionId
        self.worktreePath = worktreePath; self.branch = branch; self.executionBackend = executionBackend
        self.resolvedModel = resolvedModel; self.reasoningEffort = reasoningEffort; self.updatedAtMs = updatedAtMs
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id); title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        verifyCheckNumber = try c.decodeIfPresent(Int.self, forKey: .verifyCheckNumber)
        assignment = try c.decodeIfPresent(AppleTaskAssignment.self, forKey: .assignment)
        claimedByNodeID = try c.decodeIfPresent(String.self, forKey: .claimedByNodeID)
        modelSource = try c.decodeIfPresent(String.self, forKey: .modelSource)
        waitingForCoordinator = try c.decodeIfPresent(Bool.self, forKey: .waitingForCoordinator) ?? false
        role = try c.decodeIfPresent(String.self, forKey: .role) ?? ""; status = try c.decodeIfPresent(String.self, forKey: .status) ?? ""
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? ""; summary = try c.decodeIfPresent(String.self, forKey: .summary)
        activeTool = try c.decodeIfPresent(String.self, forKey: .activeTool); steps = try c.decodeIfPresent(UInt32.self, forKey: .steps) ?? 0
        parentTaskId = try c.decodeIfPresent(String.self, forKey: .parentTaskId); childSessionId = try c.decodeIfPresent(String.self, forKey: .childSessionId)
        worktreePath = try c.decodeIfPresent(String.self, forKey: .worktreePath); branch = try c.decodeIfPresent(String.self, forKey: .branch)
        executionBackend = try c.decodeIfPresent(String.self, forKey: .executionBackend); resolvedModel = try c.decodeIfPresent(String.self, forKey: .resolvedModel)
        reasoningEffort = try c.decodeIfPresent(String.self, forKey: .reasoningEffort); updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated struct AppleQueuedMessageItem: Codable, Equatable, Identifiable, Sendable {
    let id, content, mode: String; let createdAtMs: Int64
    /// Why the computer could not send it by itself, in the words of the person who queued it.
    var error: AppleCanonicalError?
    enum CodingKeys: String, CodingKey { case id, content, mode, error, createdAtMs = "created_at_ms" }
    init(id: String, content: String, mode: String = "queue", createdAtMs: Int64 = 0) { self.id = id; self.content = content; self.mode = mode; self.createdAtMs = createdAtMs }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id); content = try c.decodeIfPresent(String.self, forKey: .content) ?? ""
        mode = try c.decodeIfPresent(String.self, forKey: .mode) ?? "queue"; createdAtMs = try c.decodeIfPresent(Int64.self, forKey: .createdAtMs) ?? 0
        error = try? c.decodeIfPresent(AppleCanonicalError.self, forKey: .error)
    }
}

nonisolated struct AppleConversationQueueResponse: Decodable, Sendable {
    let removed: Bool
    let item: AppleQueuedMessageItem?; let queuedMessages: [AppleQueuedMessageItem]; let cancelledActiveRun: Bool
    enum CodingKeys: String, CodingKey { case removed, item, queuedMessages = "queued_messages", cancelledActive = "cancelled_active", cancelledActiveRun = "cancelled_active_run" }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        removed = try c.decodeIfPresent(Bool.self, forKey: .removed) ?? false
        item = try c.decodeIfPresent(AppleQueuedMessageItem.self, forKey: .item)
        queuedMessages = try c.decodeIfPresent([AppleQueuedMessageItem].self, forKey: .queuedMessages) ?? []
        cancelledActiveRun = try c.decodeIfPresent(Bool.self, forKey: .cancelledActive) ?? (try c.decodeIfPresent(Bool.self, forKey: .cancelledActiveRun)) ?? false
    }
}

nonisolated enum AppleQueueCopy {
    private static let strings: [String: (header: String, send: String, steer: String, remove: String)] = [
        "zh-Hans": ("待处理队列", "加入队列", "立即发送", "移出队列"),
        "zh-Hant": ("待處理佇列", "加入佇列", "立即傳送", "移出佇列"),
        "ja": ("待機キュー", "キューに追加", "今すぐ送信", "キューから削除"),
        "ko": ("대기열", "대기열에 추가", "지금 전송", "대기열에서 제거"),
        "de": ("Warteschlange", "In Warteschlange", "Sofort senden", "Aus Warteschlange entfernen"),
        "es": ("En cola", "Añadir a la cola", "Enviar ahora", "Quitar de la cola"),
        "fr": ("File d’attente", "Mettre en file", "Envoyer maintenant", "Retirer de la file"),
        "ru": ("Очередь", "В очередь", "Отправить сейчас", "Убрать из очереди"),
        "pt-BR": ("Na fila", "Enfileirar mensagem", "Enviar agora", "Remover da fila"),
        "ar": ("في قائمة الانتظار", "إضافة إلى القائمة", "إرسال الآن", "إزالة من القائمة"),
        "it": ("In coda", "Metti in coda", "Invia ora", "Rimuovi dalla coda"),
        "hi": ("कतार में", "संदेश कतार में जोड़ें", "अभी भेजें", "कतार से हटाएं"),
        "id": ("Dalam antrean", "Antrekan pesan", "Kirim sekarang", "Hapus dari antrean"),
    ]
    private static var language: String {
        let p = Locale.preferredLanguages.first?.lowercased() ?? "en"
        if ["zh-hant", "zh-tw", "zh-hk", "zh-mo"].contains(where: p.hasPrefix) { return "zh-Hant" }
        if p.hasPrefix("zh") { return "zh-Hans" }
        if p.hasPrefix("pt") { return "pt-BR" }
        if p.hasPrefix("in") { return "id" }
        return ["ja", "ko", "de", "es", "fr", "ru", "ar", "it", "hi", "id"].first(where: p.hasPrefix) ?? "en"
    }
    static var empty: String {
        ["zh-Hans": "队列为空。请在 /now 后输入要发送的消息。", "zh-Hant": "佇列是空的。請在 /now 後輸入要傳送的訊息。",
         "ja": "キューは空です。/now の後に送信するメッセージを入力してください。",
         "ko": "대기열이 비어 있습니다. /now 뒤에 보낼 메시지를 입력하세요.",
         "de": "Die Warteschlange ist leer. Geben Sie nach /now Ihre Nachricht ein.",
         "es": "La cola está vacía. Escribe el mensaje después de /now.",
         "fr": "La file d’attente est vide. Saisissez le message après /now.",
         "ru": "Очередь пуста. Введите сообщение после /now.",
         "pt-BR": "A fila está vazia. Digite uma mensagem após /now.",
         "ar": "قائمة الانتظار فارغة. اكتب رسالة بعد /now.",
         "it": "La coda è vuota. Digita un messaggio dopo /now.",
         "hi": "कतार खाली है। /now के बाद संदेश लिखें।",
         "id": "Antrean kosong. Ketik pesan setelah /now."][language]
            ?? "The queue is empty. Type a message after /now."
    }
    static var textOnly: String {
        ["zh-Hans": "队列只支持纯文本。带附件或 @专家的消息，请等当前回复结束后再发送。",
         "zh-Hant": "佇列只支援純文字。若訊息包含附件或 @專家，請等目前的回覆結束後再傳送。",
         "ja": "キューにはテキストのみ追加できます。添付ファイルや @エキスパート を含むメッセージは、現在の応答が終わってから送信してください。",
         "ko": "대기열에는 텍스트만 추가할 수 있습니다. 첨부 파일이나 @전문가가 포함된 메시지는 현재 답변이 끝난 후 보내세요.",
         "de": "Nur Text lässt sich einreihen. Senden Sie Nachrichten mit Anhängen oder @Experten nach der aktuellen Antwort.",
         "es": "La cola solo admite texto. Espera a que termine la respuesta para enviar adjuntos o mencionar a @expertos.",
         "fr": "Seul le texte peut être mis en attente. Attendez la fin de la réponse pour envoyer des pièces jointes ou mentionner des @experts.",
         "ru": "В очередь можно добавить только текст. Сообщения с вложениями или @экспертами отправьте после завершения ответа.",
         "pt-BR": "Apenas texto simples pode ser enfileirado. Aguarde a resposta terminar para enviar anexos ou mencionar @especialistas.",
         "ar": "يمكن إضافة النص العادي فقط إلى قائمة الانتظار. انتظر انتهاء الرد لإرسال المرفقات أو الإشارة إلى @خبير.",
         "it": "Solo testo semplice può essere messo in coda. Attendi la fine della risposta per inviare allegati o menzionare @esperti.",
         "hi": "केवल सादा टेक्स्ट कतार में जोड़ा जा सकता है। अटैचमेंट या @विशेषज्ञ के लिए इस उत्तर के समाप्त होने की प्रतीक्षा करें।",
         "id": "Hanya teks biasa yang dapat diantrekan. Tunggu balasan ini selesai sebelum mengirim lampiran atau menyebut @pakar."][language]
            ?? "Only plain text can be queued. Wait for this reply to finish before sending attachments or @expert mentions."
    }
    static var stale: String {
        ["zh-Hans": "待发送消息已变化，自动发送已暂停。请检查队列。", "zh-Hant": "待傳送的訊息已變更，自動傳送已暫停。請檢查佇列。",
         "ja": "送信待ちの内容が変わったため、自動送信を一時停止しました。キューを確認してください。",
         "ko": "대기 중인 메시지가 변경되어 자동 전송을 일시 중지했습니다. 대기열을 확인하세요.",
         "de": "Die Warteschlange wurde geändert. Automatischer Versand pausiert. Prüfen Sie die Warteschlange.",
         "es": "Cambió la cola de mensajes. Se pausó el envío automático. Revisa la cola.",
         "fr": "La file d’attente a changé. L’envoi automatique est suspendu. Vérifiez les messages en attente.",
         "ru": "Очередь изменилась. Автоматическая отправка приостановлена. Проверьте очередь.",
         "pt-BR": "A fila mudou. O envio automático foi pausado. Verifique as mensagens na fila.",
         "ar": "تغيّرت قائمة الانتظار. تم إيقاف الإرسال التلقائي مؤقتًا. تحقّق من رسائلك المنتظرة.",
         "it": "La coda è cambiata. L’invio automatico è in pausa. Controlla i messaggi in coda.",
         "hi": "कतार बदल गई है। स्वचालित भेजना रोका गया है। अपने कतारबद्ध संदेश जांचें।",
         "id": "Antrean berubah. Pengiriman otomatis dijeda. Periksa pesan dalam antrean."][language]
            ?? "The queue changed. Automatic sending is paused. Check your queued messages."
    }
    static var failure: String {
        ["zh-Hans": "队列更新失败，请刷新后重试。", "zh-Hant": "佇列更新失敗，請重新整理後再試。",
         "ja": "キューを更新できません。再読み込みして再試行してください。", "ko": "대기열을 업데이트하지 못했습니다. 새로 고친 후 다시 시도하세요.",
         "de": "Warteschlange konnte nicht aktualisiert werden. Bitte neu laden und erneut versuchen.",
         "es": "No se pudo actualizar la cola. Recarga e inténtalo de nuevo.",
         "fr": "Échec de la mise à jour de la file. Actualisez et réessayez.",
         "ru": "Не удалось обновить очередь. Обновите страницу и повторите попытку.",
         "pt-BR": "Não foi possível atualizar a fila. Atualize e tente novamente.",
         "ar": "تعذّر تحديث قائمة الانتظار. حدّث الصفحة وحاول مرة أخرى.",
         "it": "Impossibile aggiornare la coda. Aggiorna e riprova.",
         "hi": "कतार अपडेट नहीं हो सकी। रीफ़्रेश करें और पुनः प्रयास करें।",
         "id": "Tidak dapat memperbarui antrean. Muat ulang dan coba lagi."][language]
            ?? "Could not update the queue. Refresh and try again."
    }
    private static var current: (header: String, send: String, steer: String, remove: String) {
        return strings[language] ?? ("Queued", "Queue message", "Send now", "Remove from queue")
    }
    static func queuedHeader(count: Int) -> String { "\(current.header) · \(count)" }
    static var queueSend: String { current.send }
    static var steerNow: String { current.steer }
    static var interruptAndSend: String {
        ["zh-Hans": "中断并发送", "zh-Hant": "中斷並傳送", "ja": "中断して送信", "ko": "중단 후 전송",
         "de": "Stoppen und senden", "es": "Detener y enviar", "fr": "Arrêter et envoyer",
         "ru": "Остановить и отправить", "pt-BR": "Parar e enviar", "ar": "إيقاف وإرسال",
         "it": "Interrompi e invia", "hi": "रोकें और भेजें", "id": "Hentikan dan kirim"][language] ?? "Stop and send"
    }
    static var queueRemove: String { current.remove }
    static func queueJump(toStart: Bool) -> String {
        let labels = [
            "zh-Hans": ("回到首条", "查看末条"), "zh-Hant": ("回到第一則", "查看最後一則"),
            "ja": ("先頭へ", "末尾へ"), "ko": ("처음으로", "끝으로"),
            "de": ("Zum Anfang", "Zum Ende"), "es": ("Ir al inicio", "Ir al final"),
            "fr": ("Début de la file", "Fin de la file"), "ru": ("В начало", "В конец"),
            "pt-BR": ("Ir ao início", "Ir ao final"), "ar": ("الانتقال إلى الأول", "الانتقال إلى الأخير"),
            "it": ("Vai all'inizio", "Vai alla fine"), "hi": ("पहले पर जाएं", "अंतिम पर जाएं"),
            "id": ("Ke awal", "Ke akhir"),
        ][language] ?? ("Go to first", "Go to last")
        return toStart ? labels.0 : labels.1
    }
}

nonisolated struct AppleConversationHandoff: Codable, Equatable, Sendable {
    let conversation_id: String
    let source_host_id: String?
    let active, owned: Bool
    let expires_at_ms, ttl_ms: Int64
}

nonisolated struct AppleConversationRuntimeSnapshot: Codable, Equatable, Sendable {
    let handoff: AppleConversationHandoff?
    let schemaVersion: UInt32; let conversationID: String; let revision: UInt64; let phase: AppleConversationPhase
    let activeRunID: String?; let liveTurn: AppleLiveTurnSnapshot?
    let pendingInteractions: [AppleRuntimePendingInteraction]; let queuedMessages: [AppleQueuedMessageItem]
    let control: AppleConversationControlState; public var backgroundTasks: [AppleBackgroundTaskSummary]
    let lastError: String?; public var lastErrorDetail: AppleCanonicalError?; let updatedAtMs: Int64
    /// What to ask a Host from next time. A Host of an earlier version does not send it.
    let follow: String?

    enum CodingKeys: String, CodingKey {
        case revision, phase, control, handoff, follow, schemaVersion = "schema_version", conversationID = "conversation_id"
        case activeRunID = "active_run_id", liveTurn = "live_turn", pendingInteractions = "pending_interactions"
        case queuedMessages = "queued_messages", backgroundTasks = "background_tasks"
        case lastError = "last_error", lastErrorDetail = "last_error_detail", updatedAtMs = "updated_at_ms"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        handoff = try c.decodeIfPresent(AppleConversationHandoff.self, forKey: .handoff)
        schemaVersion = try c.decodeIfPresent(UInt32.self, forKey: .schemaVersion) ?? 1; conversationID = try c.decode(String.self, forKey: .conversationID)
        revision = try c.decodeIfPresent(UInt64.self, forKey: .revision) ?? 0; phase = try c.decodeIfPresent(AppleConversationPhase.self, forKey: .phase) ?? .idle
        activeRunID = try c.decodeIfPresent(String.self, forKey: .activeRunID); liveTurn = try c.decodeIfPresent(AppleLiveTurnSnapshot.self, forKey: .liveTurn)
        pendingInteractions = try c.decodeIfPresent([AppleRuntimePendingInteraction].self, forKey: .pendingInteractions) ?? []
        queuedMessages = try c.decodeIfPresent([AppleQueuedMessageItem].self, forKey: .queuedMessages) ?? []
        control = try c.decodeIfPresent(AppleConversationControlState.self, forKey: .control) ?? AppleConversationControlState()
        backgroundTasks = try c.decodeIfPresent([AppleBackgroundTaskSummary].self, forKey: .backgroundTasks) ?? []
        lastError = try c.decodeIfPresent(String.self, forKey: .lastError); lastErrorDetail = try c.decodeIfPresent(AppleCanonicalError.self, forKey: .lastErrorDetail)
        updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
        follow = try c.decodeIfPresent(String.self, forKey: .follow)
    }

    var pendingApprovals: [AppleRuntimePendingInteraction] { pendingInteractions.filter { $0.kind == "approval" } }
    var pendingQuestions: [AppleRuntimePendingInteraction] { pendingInteractions.filter { $0.kind == "user_question" } }
    var pendingDeviceTools: [AppleRuntimePendingInteraction] { pendingInteractions.filter { $0.kind == "device_tool" } }
}

nonisolated struct AppleInspectorGoalProjection: Decodable, Equatable, Sendable {
    struct Todo: Decodable, Equatable, Identifiable, Sendable { let id, content, status: String }
    typealias Tasks = AppleInspectorTaskList
    struct Requirement: Decodable, Equatable, Identifiable, Sendable { let id, description, status: String }
    struct Work: Decodable, Equatable, Sendable {
        struct Entry: Decodable, Equatable, Identifiable, Sendable { let id, content: String; let progress, supersedes: String? }
        let entries: [Entry]
        var current: [Entry] {
            let replaced = Set(entries.compactMap(\.supersedes))
            return entries.filter { !replaced.contains($0.id) }
        }
    }
    struct Goal: Decodable, Equatable, Sendable {
        let id, objective, status: String
        let constraints: [String]?
        let next_wake_at_epoch_ms: Int64?
        let requirements: [String: Requirement]
        let work: Work
        var constraintsOutsideRequirements: [String] {
            var shown = Set(requirements.values.map { $0.description.trimmingCharacters(in: .whitespacesAndNewlines) })
            return (constraints ?? []).filter {
                let text = $0.trimmingCharacters(in: .whitespacesAndNewlines)
                return !text.isEmpty && shown.insert(text).inserted
            }
        }
    }
    let active: Goal?
    let can_submit: Bool?
    let can_pause, can_resume, can_cancel: Bool
    let control_token: String?
    let applied_operations: [String: AppleGoalOperation]?

    var canStart: Bool {
        if let can_submit { return can_submit }
        guard let active else { return true }
        return ["completed", "failed", "cancelled"].contains(active.status)
    }

    var hasControls: Bool {
        active != nil && control_token?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
            && (can_pause || can_resume || can_cancel)
    }
}

nonisolated struct AppleInspectorProgress: Decodable, Equatable, Sendable {
    struct Plan: Decodable, Equatable, Sendable {
        let conversation_id: String
        let todos: [AppleInspectorGoalProjection.Todo]
        let revision, updatedAtMs: UInt64

        enum CodingKeys: String, CodingKey {
            case conversation_id, todos, revision, updatedAtMs = "updated_at_ms"
        }

        init(from decoder: Decoder) throws {
            let fields = try decoder.container(keyedBy: CodingKeys.self)
            conversation_id = try fields.decode(String.self, forKey: .conversation_id)
            todos = try fields.decode([AppleInspectorGoalProjection.Todo].self, forKey: .todos)
            // Earlier v2 paired hosts omitted these two fields.
            revision = try fields.decodeIfPresent(UInt64.self, forKey: .revision) ?? 0
            updatedAtMs = try fields.decodeIfPresent(UInt64.self, forKey: .updatedAtMs) ?? 0
        }
    }

    let source_host_id: String?
    let conversation_id: String
    let goal_projection: AppleInspectorGoalProjection?
    let task_projection: AppleInspectorTaskList?
    let plan: Plan?

    func matches(owner: String, host: String?) -> Bool {
        !owner.isEmpty && conversation_id.utf8.elementsEqual(owner.utf8)
            && source_host_id == host && plan.map { $0.conversation_id.utf8.elementsEqual(owner.utf8) } != false
    }
}

/// Short-lived display data only. Each application runtime owns its cache.
/// Controls and outstanding commands always require a fresh Core observation.
@MainActor
final class AppleInspectorDisplayCache<Entry> {
    private var entries: [String: (at: ContinuousClock.Instant, value: Entry)] = [:]

    subscript(owner: String) -> Entry? {
        get {
            guard let row = entries[owner], row.at.duration(to: .now) < .seconds(45) else { return nil }
            return row.value
        }
        set {
            guard let newValue else { entries.removeValue(forKey: owner); return }
            if entries[owner] == nil, entries.count >= 12,
               let oldest = entries.min(by: { $0.value.at < $1.value.at })?.key {
                entries.removeValue(forKey: oldest)
            }
            entries[owner] = (.now, newValue)
        }
    }
}

/// A task handed to another agent. Core writes every text and decides which actions fit.
nonisolated struct AppleDispatchedTask: Decodable, Equatable, Sendable {
    struct Notice: Decodable, Equatable, Sendable {
        let text, tone: String
        let at_ms: Int64?
        let detail: String?
    }

    struct Run: Decodable, Equatable, Sendable {
        let title, status, tone: String
        let count: String?
        let actions: [AppleCoreAction]
    }

    let status, tone, agent: String
    let progress, files: String?
    let insertions, deletions: Int
    let notice: Notice?
    let actions: [AppleCoreAction]
    let run: Run?

    /// It works or waits for a decision.
    var isOpen: Bool { ["active", "waiting", "attention"].contains(tone) }
}

/// A changed file as Core reads it from Git, with every word in the language of the reader.
nonisolated struct AppleChangedFile: Decodable, Identifiable, Equatable, Sendable {
    let id, path, name, folder, mark, tone, state, patch: String
    let from, note: String?
    let added, removed: Int

    /// The changed lines, without the lines that only name the file.
    var body: String {
        if patch.hasPrefix("@@") { return patch }
        return patch.range(of: "\n@@").map { String(patch[patch.index(after: $0.lowerBound)...]) } ?? ""
    }
    /// Stands in place of lines when the file has none to show.
    var remark: String { [from.map { "\($0) → \(path)." }, note].compactMap { $0 }.joined(separator: " ") }
}

nonisolated struct AppleInspectorTaskList: Decodable, Equatable, Sendable {
    struct Lineage: Decodable, Equatable, Sendable { let parent_task_id, child_session_id, title: String? }
    struct Item: Decodable, Equatable, Identifiable, Sendable {
        let id, owner_session_id, state: String
        let waiting_for_coordinator: Bool?
        let verify_check_number: Int?
        let assignment: AppleTaskAssignment?
        let claimed_by_node_id, model_source: String?

        func displayTitle(locale: Locale) -> String? {
            AppleWorkerText(locale).taskTitle(assignment, check: verify_check_number) ?? title
        }

        func assignmentDetail(locale: Locale) -> String? {
            AppleWorkerText(locale).assignmentDetail(assignment, check: verify_check_number,
                                                    claimedBy: claimed_by_node_id, modelSource: model_source)
        }

        // Older task lists also project the worker's OS/capability into expert_name.
        var displayedExpertName: String? {
            guard assignment == nil, verify_check_number == nil, claimed_by_node_id == nil, model_source == nil else { return nil }
            return expert_name
        }

        let current_step, kind, title, expert_id, expert_name, execution_backend, resolved_model, reasoning_effort: String?
        let progress: Double?
        let lineage: Lineage?
        /// The state in the words of Core, and how it is shown.
        let status_text, tone: String?
        /// What the person can do with it.
        let actions: [AppleCoreAction]?
        /// Only a task handed to another agent has this.
        let view: AppleDispatchedTask?

        init(
            id: String, owner_session_id: String, state: String, current_step: String?,
            kind: String? = nil, title: String? = nil, expert_id: String? = nil, expert_name: String? = nil,
            execution_backend: String? = nil, resolved_model: String? = nil, reasoning_effort: String? = nil,
            progress: Double? = nil, lineage: Lineage? = nil, waiting_for_coordinator: Bool? = nil,
            verify_check_number: Int? = nil, assignment: AppleTaskAssignment? = nil,
            claimed_by_node_id: String? = nil, model_source: String? = nil, status_text: String? = nil, tone: String? = nil,
            actions: [AppleCoreAction]? = nil, view: AppleDispatchedTask? = nil
        ) {
            self.view = view; self.status_text = status_text; self.tone = tone; self.actions = actions
            self.verify_check_number = verify_check_number
            self.assignment = assignment
            self.claimed_by_node_id = claimed_by_node_id
            self.model_source = model_source
            self.waiting_for_coordinator = waiting_for_coordinator
            self.id = id; self.owner_session_id = owner_session_id; self.state = state; self.current_step = current_step
            self.kind = kind; self.title = title; self.expert_id = expert_id; self.expert_name = expert_name
            self.execution_backend = execution_backend; self.resolved_model = resolved_model
            self.reasoning_effort = reasoning_effort; self.progress = progress; self.lineage = lineage
        }

        var isActive: Bool { ["running", "in_progress", "executing", "queued", "waiting", "pending"].contains(state.lowercased()) }
        var routingPillText: String? { appleTaskRoutingPillText(executionBackend: execution_backend, resolvedModel: resolved_model) }
    }
    let order: [String]
    let tasks: [String: Item]

    /// Display-only rows are not execution handles or cancellation receipts.
    func items(for owner: String) -> [Item] {
        guard !owner.isEmpty else { return [] }
        let uuid = UUID(uuidString: owner)
        var seen = Set<String>()
        return order.compactMap { key in
            guard !key.isEmpty, let item = tasks[key], key.utf8.elementsEqual(item.id.utf8),
                  item.owner_session_id.utf8.elementsEqual(owner.utf8)
                    || (uuid != nil && UUID(uuidString: item.owner_session_id) == uuid),
                  seen.insert(key).inserted else { return nil }
            return item
        }
    }
}

nonisolated struct AppleHostTaskListItem: Decodable, Equatable, Sendable {
    let id, title, kind, status: String
    let waiting_for_coordinator: Bool?
    let verify_check_number: Int?
    let assignment: AppleTaskAssignment?
    let claimed_by_node_id, model_source: String?
    func displayTitle(locale: Locale) -> String? {
        AppleWorkerText(locale).taskTitle(assignment, check: verify_check_number) ?? title
    }
    let role, summary, parent_task_id, child_session_id, execution_backend, resolved_model, reasoning_effort: String?
    let view: AppleDispatchedTask?
    var routingPillText: String? { appleTaskRoutingPillText(executionBackend: execution_backend, resolvedModel: resolved_model) }

    static func decode(_ object: [String: Any], conversationID: String) throws -> [Self]? {
        guard let rows = object["tasks"] as? [Any] else { return nil }
        guard object["session_id"] as? String == conversationID, object["format"].map({ $0 as? String == "task_list_v1" }) != false else { throw CocoaError(.coderReadCorrupt) }
        let items = try AppleJSONCodec.decoder.decode([Self].self, from: JSONSerialization.data(withJSONObject: rows))
        var idsByKind = [String: Set<String>]()
        for item in items {
            guard !item.id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, idsByKind[item.kind, default: []].insert(item.id).inserted else { throw CocoaError(.coderReadCorrupt) }
        }
        return items
    }
}

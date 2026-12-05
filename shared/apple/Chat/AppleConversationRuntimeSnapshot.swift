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
}

nonisolated struct AppleConversationControlState: Codable, Equatable, Sendable {
    var draftText: String
    var permissionProfile: String
    var planMode: Bool
    var projectionCursor: UInt64
    var modelOverride: String?
    var reasoningEffort: String?
    var updatedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case draftText = "draft_text"
        case permissionProfile = "permission_profile"
        case planMode = "plan_mode"
        case projectionCursor = "projection_cursor"
        case modelOverride = "model_override"
        case reasoningEffort = "reasoning_effort"
        case updatedAtMs = "updated_at_ms"
    }

    init(
        draftText: String = "",
        permissionProfile: String = "cautious",
        planMode: Bool = false,
        projectionCursor: UInt64 = 0,
        modelOverride: String? = nil,
        reasoningEffort: String? = nil,
        updatedAtMs: Int64 = 0
    ) {
        self.draftText = draftText
        self.permissionProfile = permissionProfile
        self.planMode = planMode
        self.projectionCursor = projectionCursor
        self.modelOverride = modelOverride
        self.reasoningEffort = reasoningEffort
        self.updatedAtMs = updatedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.draftText = try c.decodeIfPresent(String.self, forKey: .draftText) ?? ""
        self.permissionProfile = try c.decodeIfPresent(String.self, forKey: .permissionProfile) ?? "cautious"
        self.planMode = try c.decodeIfPresent(Bool.self, forKey: .planMode) ?? false
        self.projectionCursor = try c.decodeIfPresent(UInt64.self, forKey: .projectionCursor) ?? 0
        self.modelOverride = try c.decodeIfPresent(String.self, forKey: .modelOverride)
        self.reasoningEffort = try c.decodeIfPresent(String.self, forKey: .reasoningEffort)
        self.updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated struct AppleConversationControlPatch: Encodable, Equatable, Sendable {
    var draftText: String?
    var permissionProfile: String?
    var planMode: Bool?
    var projectionCursor: UInt64?
    var modelOverride: String?
    var clearModelOverride: Bool
    var reasoningEffort: String?
    var clearReasoningEffort: Bool

    enum CodingKeys: String, CodingKey {
        case draftText = "draft_text"
        case permissionProfile = "permission_profile"
        case planMode = "plan_mode"
        case projectionCursor = "projection_cursor"
        case modelOverride = "model_override"
        case reasoningEffort = "reasoning_effort"
    }

    init(
        draftText: String? = nil,
        permissionProfile: String? = nil,
        planMode: Bool? = nil,
        projectionCursor: UInt64? = nil,
        modelOverride: String? = nil,
        clearModelOverride: Bool = false,
        reasoningEffort: String? = nil,
        clearReasoningEffort: Bool = false
    ) {
        self.draftText = draftText
        self.permissionProfile = permissionProfile
        self.planMode = planMode
        self.projectionCursor = projectionCursor
        self.modelOverride = modelOverride
        self.clearModelOverride = clearModelOverride
        self.reasoningEffort = reasoningEffort
        self.clearReasoningEffort = clearReasoningEffort
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encodeIfPresent(draftText, forKey: .draftText)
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
    let toolName: String?
    let reason: String?
    let question: String?
    let options: [String]?
    let expiresAtMs: Int64?

    var id: String { requestID }

    enum CodingKeys: String, CodingKey {
        case kind
        case requestID = "request_id"
        case conversationID = "conversation_id"
        case toolName = "tool_name"
        case reason
        case question
        case options
        case expiresAtMs = "expires_at_ms"
    }
}

nonisolated struct AppleLiveTurnSnapshot: Codable, Equatable, Sendable {
    let runID: String
    let model: String
    let text: String
    let reasoning: String
    let startedAtMs: Int64
    let updatedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case runID = "run_id"
        case model
        case text
        case reasoning
        case startedAtMs = "started_at_ms"
        case updatedAtMs = "updated_at_ms"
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
    public let updatedAtMs: Int64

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
        self.updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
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

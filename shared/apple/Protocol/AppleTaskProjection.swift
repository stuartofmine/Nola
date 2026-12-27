// SPDX-License-Identifier: AGPL-3.0-only
// Core task snapshots and updates share the same ownership and receipt checks.
import Foundation

#if os(macOS)
typealias TaskRunResult = MacRunResult
#else
typealias TaskRunResult = IOSRunResult
#endif

nonisolated public enum AgentCoreTaskKind: String, Codable, Sendable {
    case agent
    case tool
    case skill
    case dataRefresh = "data_refresh"

    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .tool
    }
}

nonisolated public enum AgentCoreTaskState: String, Codable, Sendable {
    case queued, running, waiting, suspended, completed, sealed, failed, cancelled
    case retryWaiting = "retry_waiting"

    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .waiting
    }

    public var isActive: Bool { !isTerminal }
    public var isTerminal: Bool {
        self == .completed || self == .sealed || self == .failed || self == .cancelled
    }
}

nonisolated public struct AgentCoreTaskDurability: Codable, Hashable, Sendable {
#if os(macOS)
    let runResult: MacCanonicalJSONValue?
#else
    public let runResult: AgentCoreJSONValue?
#endif
    public let resultDigest: String?
    public let terminalReceiptID: String?
    public let workerId: String?
    public let ownershipToken: String?
    public let leaseUntilEpochMs: Int64?
    public let lastHeartbeatEpochMs: Int64?
    public let retryCount: UInt32?
    public let retryAtEpochMs: Int64?
    public let lastError: String?
    public let inputWatermark: Int64?
    public let completionWatermark: Int64?

    enum CodingKeys: String, CodingKey {
        case runResult = "run_result"
        case resultDigest = "result_digest"
        case terminalReceiptID = "terminal_receipt_id"
        case workerId = "worker_id"
        case ownershipToken = "ownership_token"
        case leaseUntilEpochMs = "lease_until_epoch_ms"
        case lastHeartbeatEpochMs = "last_heartbeat_epoch_ms"
        case retryCount = "retry_count"
        case retryAtEpochMs = "retry_at_epoch_ms"
        case lastError = "last_error"
        case inputWatermark = "input_watermark"
        case completionWatermark = "completion_watermark"
    }
}

nonisolated public struct AgentCoreTaskLineage: Codable, Hashable, Sendable {
    public let parentTaskID: String?
    public let childSessionID: String?
    public let parentCallID: String?
    public let permissionScopeID: String?
    public let cancellationScopeID: String?
    public let title: String?

    public init(
        parentTaskID: String? = nil,
        childSessionID: String? = nil,
        parentCallID: String? = nil,
        permissionScopeID: String? = nil,
        cancellationScopeID: String? = nil,
        title: String? = nil
    ) {
        self.parentTaskID = parentTaskID
        self.childSessionID = childSessionID
        self.parentCallID = parentCallID
        self.permissionScopeID = permissionScopeID
        self.cancellationScopeID = cancellationScopeID
        self.title = title
    }

    enum CodingKeys: String, CodingKey {
        case parentTaskID = "parent_task_id"
        case childSessionID = "child_session_id"
        case parentCallID = "parent_call_id"
        case permissionScopeID = "permission_scope_id"
        case cancellationScopeID = "cancellation_scope_id"
        case title
    }
}

/// An assignment describes the requested execution target. Only a lease
/// supplies the actual worker, and neither field grants child-session access.
nonisolated public struct AppleTaskAssignment: Codable, Hashable, Sendable {
    public let kind: String
    public let name, botID, targetNodeID: String?

    enum CodingKeys: String, CodingKey {
        case kind, name, botID = "bot_id", targetNodeID = "target_node_id"
    }

    var displayName: String? {
        guard let name = name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else { return nil }
        return name
    }
}

nonisolated public struct AgentCoreTaskHandle: Codable, Hashable, Identifiable, Sendable {
    public let id: String
    public let ownerSessionId: String
    public let ownerTurnId: String
    public let kind: AgentCoreTaskKind
    public let state: AgentCoreTaskState
    public let progress: Double?
    public let currentStep: String?
    public let statusMessage: String?
    public let resultRef: String?
    public let verifyCheckNumber: Int?
    public let assignment: AppleTaskAssignment?
    public let claimedByNodeID, modelSource: String?
    public let waitingForCoordinator: Bool
    public let cancelRequested: Bool
    public let lineage: AgentCoreTaskLineage?
    public let durability: AgentCoreTaskDurability?
    public let executionBackend: String?
    public let resolvedModel: String?
    public let reasoningEffort: String?

    public init(
        id: String,
        ownerSessionId: String,
        ownerTurnId: String,
        kind: AgentCoreTaskKind,
        state: AgentCoreTaskState,
        progress: Double? = nil,
        currentStep: String? = nil,
        statusMessage: String? = nil,
        resultRef: String? = nil,
        cancelRequested: Bool = false,
        waitingForCoordinator: Bool = false,
        verifyCheckNumber: Int? = nil,
        assignment: AppleTaskAssignment? = nil,
        claimedByNodeID: String? = nil,
        modelSource: String? = nil,
        lineage: AgentCoreTaskLineage? = nil,
        durability: AgentCoreTaskDurability? = nil,
        executionBackend: String? = nil,
        resolvedModel: String? = nil,
        reasoningEffort: String? = nil
    ) {
        self.id = id
        self.ownerSessionId = ownerSessionId
        self.ownerTurnId = ownerTurnId
        self.kind = kind
        self.state = state
        self.progress = progress
        self.currentStep = currentStep
        self.statusMessage = statusMessage
        self.resultRef = resultRef
        self.cancelRequested = cancelRequested
        self.verifyCheckNumber = verifyCheckNumber
        self.assignment = assignment
        self.claimedByNodeID = claimedByNodeID
        self.modelSource = modelSource
        self.waitingForCoordinator = waitingForCoordinator
        self.lineage = lineage
        self.durability = durability
        self.executionBackend = executionBackend
        self.resolvedModel = resolvedModel
        self.reasoningEffort = reasoningEffort
    }

    enum CodingKeys: String, CodingKey {
        case id, kind, state, progress, lineage, durability
        case ownerSessionId = "owner_session_id"
        case ownerTurnId = "owner_turn_id"
        case currentStep = "current_step"
        case statusMessage = "status_message"
        case resultRef = "result_ref"
        case cancelRequested = "cancel_requested"
        case verifyCheckNumber = "verify_check_number"
        case assignment, claimedByNodeID = "claimed_by_node_id", modelSource = "model_source"
        case waitingForCoordinator = "waiting_for_coordinator"
        case executionBackend = "execution_backend"
        case resolvedModel = "resolved_model"
        case reasoningEffort = "reasoning_effort"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        id = try values.decode(String.self, forKey: .id)
        ownerSessionId = try values.decode(String.self, forKey: .ownerSessionId)
        ownerTurnId = try values.decode(String.self, forKey: .ownerTurnId)
        kind = try values.decode(AgentCoreTaskKind.self, forKey: .kind)
        state = try values.decode(AgentCoreTaskState.self, forKey: .state)
        progress = try values.decodeIfPresent(Double.self, forKey: .progress)
        currentStep = try values.decodeIfPresent(String.self, forKey: .currentStep)
        statusMessage = try values.decodeIfPresent(String.self, forKey: .statusMessage)
        resultRef = try values.decodeIfPresent(String.self, forKey: .resultRef)
        cancelRequested = try values.decodeIfPresent(Bool.self, forKey: .cancelRequested) ?? false
        verifyCheckNumber = try values.decodeIfPresent(Int.self, forKey: .verifyCheckNumber)
        assignment = try values.decodeIfPresent(AppleTaskAssignment.self, forKey: .assignment)
        claimedByNodeID = try values.decodeIfPresent(String.self, forKey: .claimedByNodeID)
        modelSource = try values.decodeIfPresent(String.self, forKey: .modelSource)
        waitingForCoordinator = try values.decodeIfPresent(Bool.self, forKey: .waitingForCoordinator) ?? false
        lineage = try values.decodeIfPresent(AgentCoreTaskLineage.self, forKey: .lineage)
        durability = try values.decodeIfPresent(AgentCoreTaskDurability.self, forKey: .durability)
        executionBackend = try values.decodeIfPresent(String.self, forKey: .executionBackend)
        resolvedModel = try values.decodeIfPresent(String.self, forKey: .resolvedModel)
        reasoningEffort = try values.decodeIfPresent(String.self, forKey: .reasoningEffort)
    }

    public var routingPillText: String? {
        appleTaskRoutingPillText(executionBackend: executionBackend, resolvedModel: resolvedModel)
    }

    func verificationTitle(locale: Locale) -> String? {
        AppleWorkerText(locale).taskTitle(assignment, check: verifyCheckNumber)
    }

    func assignmentDetail(locale: Locale) -> String? {
        AppleWorkerText(locale).assignmentDetail(assignment, check: verifyCheckNumber,
                                                claimedBy: claimedByNodeID, modelSource: modelSource)
    }

    public var isStallWarning: Bool {
        currentStep?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "stall_warning"
    }

    public var isStallTimeout: Bool {
        currentStep?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "stall_timeout"
    }

    public var isStalled: Bool {
        isStallWarning || isStallTimeout
    }

    public var trimmedStatusMessage: String? {
        guard let trimmed = statusMessage?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty else { return nil }
        return trimmed
    }

    var isValid: Bool {
        !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !ownerSessionId.isEmpty
            && !ownerTurnId.isEmpty
            && progress.map { $0.isFinite && (0 ... 1).contains($0) } != false
            && currentStep.map { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } != false
            && resultRef.map { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } != false
            && hasValidResultShape
    }

    // Source and digest authenticity are verified by Core/Store, not this view projection.
    private var hasValidResultShape: Bool {
        if state != .sealed {
            return !(kind == .agent && state == .completed)
                && durability?.runResult == nil && durability?.resultDigest == nil
        }
        return sealedResult != nil
    }

    var sealedResult: TaskRunResult? {
        guard state == .sealed, kind == .agent, let raw = durability?.runResult,
              let bytes = try? JSONEncoder().encode(raw),
              let result = try? JSONDecoder().decode(TaskRunResult.self, from: bytes),
              result.value.hasRequiredEvidenceFields,
              result.conversation_id == lineage?.childSessionID,
              let digest = durability?.resultDigest,
              digest.range(of: "^[0-9a-f]{64}$", options: .regularExpression) != nil,
              let receipt = durability?.terminalReceiptID,
              !receipt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return result
    }
}

nonisolated public struct AgentCoreTaskProjection: Codable, Hashable, Sendable {
    public var revision: UInt64
    public var order: [String]
    public var tasks: [String: AgentCoreTaskHandle]
    public var guidance: [String: AgentCoreTaskGuidanceQueue]?

    public init(
        revision: UInt64 = 0,
        order: [String] = [],
        tasks: [String: AgentCoreTaskHandle] = [:],
        guidance: [String: AgentCoreTaskGuidanceQueue]? = nil
    ) {
        self.revision = revision
        self.order = order
        self.tasks = tasks
        self.guidance = guidance
    }

    private enum CodingKeys: String, CodingKey { case revision, order, tasks, guidance }
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        revision = try values.decode(UInt64.self, forKey: .revision)
        order = try values.decode([String].self, forKey: .order)
        tasks = try values.decode([String: AgentCoreTaskHandle].self, forKey: .tasks)
        guidance = try values.decodeIfPresent([String: AgentCoreTaskGuidanceQueue].self, forKey: .guidance)
        guard isConsistent else {
            throw DecodingError.dataCorruptedError(forKey: .tasks, in: values,
                debugDescription: "Invalid task identity, order or result receipt")
        }
    }

    var isConsistent: Bool {
        order.count == tasks.count && Set(order) == Set(tasks.keys)
            && tasks.allSatisfy { $0.key == $0.value.id && $0.value.isValid }
    }

    public var orderedTasks: [AgentCoreTaskHandle] { order.compactMap { tasks[$0] } }
    public func guidanceQueue(for taskID: String) -> AgentCoreTaskGuidanceQueue? {
        guidance?[taskID]
    }
}

/// The local inspector mixes actionable tasks with collaboration reports.
/// Only explicitly marked reports may omit ownership. Keep persisted handles
/// and live event decoding strict, including validation of their receipts.
nonisolated struct AppleLocalTaskProjection: Decodable, Sendable {
    private enum Row: Decodable, Sendable {
        case owned(AgentCoreTaskHandle)
        case report(AppleInspectorTaskList.Item)

        private enum Keys: String, CodingKey { case display_only, owner_turn_id }

        init(from decoder: Decoder) throws {
            let keys = try decoder.container(keyedBy: Keys.self)
            if try keys.decodeIfPresent(Bool.self, forKey: .display_only) == true {
                guard !keys.contains(.owner_turn_id) else { throw CocoaError(.coderReadCorrupt) }
                self = .report(try AppleInspectorTaskList.Item(from: decoder))
            } else {
                self = .owned(try AgentCoreTaskHandle(from: decoder))
            }
        }
    }

    private let revision: UInt64
    private let order: [String]
    private let tasks: [String: Row]
    private let guidance: [String: AgentCoreTaskGuidanceQueue]?

    func ownedTasks(for owner: String) throws -> AgentCoreTaskProjection {
        guard !owner.isEmpty, order.count == tasks.count, Set(order) == Set(tasks.keys) else {
            throw CocoaError(.coderReadCorrupt)
        }
        var handles: [String: AgentCoreTaskHandle] = [:]
        for (key, row) in tasks {
            switch row {
            case .owned(let task):
                guard task.ownerSessionId == owner else { throw CocoaError(.coderReadCorrupt) }
                handles[key] = task
            case .report(let report):
                guard !key.isEmpty, report.id == key, report.owner_session_id == owner,
                      report.kind == "agent", !report.state.isEmpty, guidance?[key] == nil else {
                    throw CocoaError(.coderReadCorrupt)
                }
            }
        }
        let result = AgentCoreTaskProjection(revision: revision, order: order.filter { handles[$0] != nil },
                                             tasks: handles, guidance: guidance)
        guard result.isConsistent else { throw CocoaError(.coderReadCorrupt) }
        return result
    }
}

nonisolated public struct AgentCoreTaskGuidanceMessage: Codable, Hashable, Identifiable, Sendable {
    public let sequence: UInt64
    public let messageID: String
    public let parentSessionID: String
    public let parentTurnID: String
    public let content: String
    public let enqueuedAtEpochMS: Int64

    public var id: String { messageID }

    enum CodingKeys: String, CodingKey {
        case sequence, content
        case messageID = "message_id"
        case parentSessionID = "parent_session_id"
        case parentTurnID = "parent_turn_id"
        case enqueuedAtEpochMS = "enqueued_at_epoch_ms"
    }
}

nonisolated public struct AgentCoreTaskGuidanceQueue: Codable, Hashable, Sendable {
    public let lastSequence: UInt64
    public let acknowledgedSequence: UInt64
    public let pending: [AgentCoreTaskGuidanceMessage]
    public let acknowledgedMessageIDs: [String]

    enum CodingKeys: String, CodingKey {
        case pending
        case lastSequence = "last_sequence"
        case acknowledgedSequence = "acknowledged_sequence"
        case acknowledgedMessageIDs = "acknowledged_message_ids"
    }
}

nonisolated public struct AgentCoreTaskEventEnvelope: Decodable, Hashable, Sendable {
    public let protocolVersion: UInt32
    public let type: String
    public let sessionId: String
    public let turnId: String
    public let cursor: UInt64
    public let revision: UInt64
    public let taskProjectionRevision: UInt64
    public let task: AgentCoreTaskHandle
    public let guidance: AgentCoreTaskGuidanceQueue?

    enum CodingKeys: String, CodingKey {
        case type, cursor, revision, task, guidance
        case protocolVersion = "protocol_version"
        case sessionId = "session_id"
        case turnId = "turn_id"
        case taskProjectionRevision = "task_projection_revision"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        protocolVersion = try values.decode(UInt32.self, forKey: .protocolVersion)
        type = try values.decode(String.self, forKey: .type)
        sessionId = try values.decode(String.self, forKey: .sessionId)
        turnId = try values.decode(String.self, forKey: .turnId)
        cursor = try values.decode(UInt64.self, forKey: .cursor)
        revision = try values.decode(UInt64.self, forKey: .revision)
        taskProjectionRevision = try values.decode(UInt64.self, forKey: .taskProjectionRevision)
        task = try values.decode(AgentCoreTaskHandle.self, forKey: .task)
        guidance = try values.decodeIfPresent(AgentCoreTaskGuidanceQueue.self, forKey: .guidance)

        guard protocolVersion == 1,
              type == "core_task_updated",
              !sessionId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !turnId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              cursor > 0,
              revision > 0,
              taskProjectionRevision > 0,
              task.isValid,
              task.ownerSessionId == sessionId,
              task.ownerTurnId == turnId else {
            throw DecodingError.dataCorrupted(.init(
                codingPath: values.codingPath,
                debugDescription: "Task update identity does not match its Core session/turn envelope."
            ))
        }

        if let guidance {
            guard guidance.acknowledgedSequence <= guidance.lastSequence,
                  guidance.pending.allSatisfy({
                      $0.parentSessionID == sessionId
                          && $0.parentTurnID == turnId
                          && $0.sequence > guidance.acknowledgedSequence
                          && $0.sequence <= guidance.lastSequence
                  }) else {
                throw DecodingError.dataCorrupted(.init(
                    codingPath: values.codingPath,
                    debugDescription: "Task guidance does not match its Core session/turn envelope."
                ))
            }
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

nonisolated enum AppleAutomationExecutionScope: Codable, Hashable, Sendable {
    case localWorkspace(root: String)
    case deviceLocal(hostID: String)
    enum CodingKeys: String, CodingKey { case kind, root, hostID = "host_id" }
    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        switch try values.decode(String.self, forKey: .kind) {
        case "local_workspace": self = .localWorkspace(root: try values.decode(String.self, forKey: .root))
        case "device_local": self = .deviceLocal(hostID: try values.decode(String.self, forKey: .hostID))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: values, debugDescription: "Unknown execution scope")
        }
    }
    func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .localWorkspace(let root): try values.encode("local_workspace", forKey: .kind); try values.encode(root, forKey: .root)
        case .deviceLocal(let host): try values.encode("device_local", forKey: .kind); try values.encode(host, forKey: .hostID)
        }
    }
}

nonisolated struct AppleAutomationExecutionLease: Codable, Equatable, Sendable {
    let occurrenceID: String
    let definitionRevision: Int64
    let workerID: String
    let leaseToken: String
    enum CodingKeys: String, CodingKey {
        case occurrenceID = "occurrence_id", definitionRevision = "definition_revision"
        case workerID = "worker_id", leaseToken = "lease_token"
    }
}

nonisolated struct AppleAutomationExecutionIdentity: Codable, Equatable, Sendable {
    let conversationID: String
    let submissionID: String
    let userMessageID: String
    let assistantMessageID: String
    enum CodingKeys: String, CodingKey {
        case conversationID = "conversation_id", submissionID = "submission_id"
        case userMessageID = "user_message_id", assistantMessageID = "assistant_message_id"
    }
}

nonisolated struct AppleAutomationExecutionBinding: Codable, Equatable, Sendable {
    let occurrenceID: String
    let definitionRevision: Int64
    let conversationID: String
    let submissionID: String
    let runID: String
    let invocationConfigDigest: String
    let boundAtMs: Int64
    enum CodingKeys: String, CodingKey {
        case occurrenceID = "occurrence_id", definitionRevision = "definition_revision"
        case conversationID = "conversation_id", submissionID = "submission_id", runID = "run_id"
        case invocationConfigDigest = "invocation_config_digest", boundAtMs = "bound_at_ms"
    }
}

nonisolated struct AppleAutomationExecutionReceipt<JSON: JournalJSONValue>: Codable, Equatable, Sendable {
    let binding: AppleAutomationExecutionBinding
    let terminal: AppleAssistantRunTerminalSeal<JSON>
    let reconciledAtMs: Int64
    enum CodingKeys: String, CodingKey {
        case binding, terminal, reconciledAtMs = "reconciled_at_ms"
    }
}

nonisolated struct AppleAutomationExecutionSpec: Codable, Hashable, Sendable {
    struct ContextRef: Codable, Hashable, Sendable {
        let kind: String
        let id: String
    }
    let prompt: String
    let executionScope: AppleAutomationExecutionScope
    let permissionProfile: String
    let modelSelection: String
    let contextRefs: [ContextRef]
    let skillRefs: [String]
    let format: String?
    let cron: String?
    let notifyChannelId: String?

    init(
        prompt: String,
        executionScope: AppleAutomationExecutionScope,
        permissionProfile: String,
        modelSelection: String,
        contextRefs: [ContextRef],
        skillRefs: [String],
        format: String? = nil,
        cron: String? = nil,
        notifyChannelId: String? = nil
    ) {
        self.prompt = prompt
        self.executionScope = executionScope
        self.permissionProfile = permissionProfile
        self.modelSelection = modelSelection
        self.contextRefs = contextRefs
        self.skillRefs = skillRefs
        self.format = format
        self.cron = cron
        self.notifyChannelId = notifyChannelId
    }

    enum CodingKeys: String, CodingKey {
        case prompt, format, cron, executionScope = "execution_scope", permissionProfile = "permission_profile"
        case modelSelection = "model_selection", contextRefs = "context_refs", skillRefs = "skill_refs"
        case notifyChannelId = "notify_channel_id"
    }
}


nonisolated struct AppleCanonicalAutomationRun: Codable, Equatable, Sendable {
    let id: String
    let automationID: String
    let definitionRevision: Int64
    let occurrenceKey: String
    let trigger: String
    let status: String
    let attempt: Int64
    let workerID: String?
    let leaseToken: String?
    let leaseUntilMs: Int64?
    let scheduledForMs: Int64
    let startedAtMs: Int64?
    let finishedAtMs: Int64?
    let nextRetryAtMs: Int64?
    let resultJSON: String?
    let errorJSON: String?
    let createdAtMs: Int64
    let updatedAtMs: Int64
    var receipt: AppleAutomationExecutionReceipt<AppleCoreJSONValue>? = nil
    var sessionID: String? = nil

    var launchFailure: String? {
        guard status == "launch_failed", let errorJSON,
              let observation = try? JSONDecoder().decode(AppleAutomationWorkerObservation.self, from: Data(errorJSON.utf8)),
              case .launchFailed(let detail) = observation else { return nil }
        return detail
    }

    private enum CodingKeys: String, CodingKey {
        case id, trigger, status, attempt, receipt
        case sessionID = "session_id"
        case automationID = "automation_id"
        case definitionRevision = "definition_revision"
        case occurrenceKey = "occurrence_key"
        case workerID = "worker_id"
        case leaseToken = "lease_token"
        case leaseUntilMs = "lease_until_ms"
        case scheduledForMs = "scheduled_for_ms"
        case startedAtMs = "started_at_ms"
        case finishedAtMs = "finished_at_ms"
        case nextRetryAtMs = "next_retry_at_ms"
        case resultJSON = "result_json"
        case errorJSON = "error_json"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
    }
}

nonisolated struct AppleAutomationExecutionObservation: Codable, Equatable, Sendable {
    let phase: AppleAutomationExecutionPhase
    let latestWorkerObservation: AppleAutomationWorkerObservation?
    let identity: AppleAutomationExecutionIdentity
    let binding: AppleAutomationExecutionBinding?
    let runStatus: String?
    let terminal: AppleAssistantRunTerminalSeal<AppleCoreJSONValue>?
    let receipt: AppleAutomationExecutionReceipt<AppleCoreJSONValue>?
    enum CodingKeys: String, CodingKey {
        case phase, identity, binding, terminal, receipt
        case latestWorkerObservation = "latest_worker_observation"
        case runStatus = "run_status"
    }
}

nonisolated enum AppleAutomationExecutionPhase: String, Codable, Sendable {
    case queued, claimed, preparing, admitted, terminal
    case admissionPending = "admission_pending"
    case launchFailed = "launch_failed"
}

/// Worker facts never grant a business outcome.
nonisolated enum AppleAutomationWorkerObservation: Codable, Equatable, Sendable {
    case preparing
    case admissionRequested
    case exited(exitCode: Int32)
    case disconnected(detail: String)
    case launchFailed(detail: String)
    /// There was nothing to do this time. The run ends without a notice.
    case skipped
    enum CodingKeys: String, CodingKey { case kind, exitCode = "exit_code", detail }
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        switch try container.decode(String.self, forKey: .kind) {
        case "preparing": self = .preparing
        case "admission_requested": self = .admissionRequested
        case "exited": self = .exited(exitCode: try container.decode(Int32.self, forKey: .exitCode))
        case "disconnected": self = .disconnected(detail: try container.decode(String.self, forKey: .detail))
        case "launch_failed": self = .launchFailed(detail: try container.decode(String.self, forKey: .detail))
        case "skipped": self = .skipped
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: container, debugDescription: "Unknown worker observation")
        }
    }
    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .preparing:
            try container.encode("preparing", forKey: .kind)
        case .admissionRequested:
            try container.encode("admission_requested", forKey: .kind)
        case .exited(let code):
            try container.encode("exited", forKey: .kind)
            try container.encode(code, forKey: .exitCode)
        case .disconnected(let detail):
            try container.encode("disconnected", forKey: .kind)
            try container.encode(detail, forKey: .detail)
        case .launchFailed(let detail):
            try container.encode("launch_failed", forKey: .kind)
            try container.encode(detail, forKey: .detail)
        case .skipped:
            try container.encode("skipped", forKey: .kind)
        }
    }
}

nonisolated struct AppleAutomationExecutionCommand: Encodable {
    let type: String
    var occurrenceID: String? = nil
    var limit: Int? = nil
    var reconciledAtMs: Int64? = nil
    var lease: AppleAutomationExecutionLease? = nil
    var observation: AppleAutomationWorkerObservation? = nil
    var observedAtMs: Int64? = nil
    enum CodingKeys: String, CodingKey {
        case type, limit, lease, observation
        case occurrenceID = "occurrence_id"
        case reconciledAtMs = "reconciled_at_ms", observedAtMs = "observed_at_ms"
    }
}

nonisolated struct AutomationIDCommand: Encodable { let type: String; let id: String }
/// How the last run of a task went, or that one goes on now. Core writes the words.
nonisolated struct AppleAutomationLastRun: Codable, Hashable, Sendable {
    let status: String
    let statusText: String
    let previewText: String?
    let createdAt: String?
    let conversationId: String?

    var date: Date? { createdAt.flatMap(AppleJSONCodec.parseISO8601Date) }
    var running: Bool { status == "running" }
    var wentWrong: Bool { AppleActivityEntry.wentWrong(status) }
}
/// What Core says about a task beside its definition.
nonisolated struct AppleAutomationView: Codable, Hashable, Sendable {
    let latestResult: AppleAutomationLastRun?
}
nonisolated struct AutomationDefinitionListCommand: Encodable {
    let type = "list"
    let locale = ComposerCommand.locale
    let timezone = TimeZone.current.identifier
}
nonisolated struct AutomationCommandEnvelope<Command: Encodable>: Encodable {
    let type = "automation"
    let command: Command
}
nonisolated struct AutomationObjectCommand<Command: Encodable>: Encodable {
    let type: String
    let command: Command
}
nonisolated struct ListAutomationRunsCommand: Encodable {
    let type: String
    let automationID: String?
    let limit: Int
    enum CodingKeys: String, CodingKey { case type, limit; case automationID = "automation_id" }
}
nonisolated struct AutomationLeaseCommand: Encodable {
    let type: String; let id: String; let workerID: String; let leaseToken: String
    let nowMs: Int64; let leaseUntilMs: Int64
    enum CodingKeys: String, CodingKey {
        case type, id
        case workerID = "worker_id"; case leaseToken = "lease_token"
        case nowMs = "now_ms"; case leaseUntilMs = "lease_until_ms"
    }
}
nonisolated struct AutomationHeartbeatCommand: Encodable {
    let type: String; let id: String; let leaseToken: String; let nowMs: Int64; let leaseUntilMs: Int64
    enum CodingKeys: String, CodingKey {
        case type, id; case leaseToken = "lease_token"
        case nowMs = "now_ms"; case leaseUntilMs = "lease_until_ms"
    }
}

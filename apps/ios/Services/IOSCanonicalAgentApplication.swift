// SPDX-License-Identifier: AGPL-3.0-only
// Typed iOS adapter for canonical Application data types and background Memory Worker execution.

import Foundation

nonisolated enum DeviceAgentCoordinatorError: LocalizedError, Sendable {
    case alreadyRunning
    case invalidTransition
    case missingTransition
    case cancellationOutcomeUnconfirmed

    var errorDescription: String? {
        switch self {
        case .alreadyRunning:
            return "A device agent turn is already running."
        case .invalidTransition:
            return "The conversation state changed unexpectedly."
        case .missingTransition:
            return "The agent turn did not reach a committed state."
        case .cancellationOutcomeUnconfirmed:
            return "Cancellation has not yet been confirmed."
        }
    }
}

nonisolated protocol IOSAgentApplicationCommandStore: Sendable {
    func executeAgentCommand(_ command: AgentCoreJSONValue) throws -> AgentCoreJSONValue
}

extension IOSApplicationRuntime: IOSAgentApplicationCommandStore {}

nonisolated enum IOSCanonicalAgentApplicationError: LocalizedError, Equatable {
    case invalidResult(String)
    case recoveryDecisionRequired

    var errorDescription: String? {
        switch self {
        case .invalidResult(let detail):
            return "Canonical Agent Application returned an invalid result: \(detail)"
        case .recoveryDecisionRequired:
            return "The previous operation has an unknown outcome. Review its recovery decision before continuing."
        }
    }
}

/// Transport envelope only. An opaque validated binding is not a reconstructed provider.
nonisolated struct IOSExactRunInvocation: Sendable, Equatable {
    let conversationID: String
    let runID: String
    let assistantMessageID: String
    let invocationConfigDigest: String
    let status: String
    let hostInvocation: AgentCoreJSONValue
    let contextBudget: AgentCoreJSONValue
    let remoteToolPlan: AgentCoreJSONValue
    let coreSessionID: String?
    let checkpointRevision: Int64?
    let checkpointEventCursor: Int64?
    let checkpointSHA256: String?
    var recoveryContext: AgentCoreJSONValue? = nil
}

nonisolated struct IOSQueuedUserAdmission: Sendable {
    let commandID: String
    let leaseOwner: String
    let deliveryAttempt: Int64
}

/// One user cancellation is one immutable command, including its operation
/// clock. A transport retry must recover that command, not create a new intent.
nonisolated struct IOSCanonicalCancellationOperation: Sendable, Equatable {
    let conversationID: String
    let runID: String
    let assistantMessageID: String
    let invocationConfigDigest: String
    let cancellationID: String
    let transitionID: String
    let committedAtMs: Int64
    let reason: String

    var command: AgentCoreJSONValue { command(requiresForegroundOwner: false) }
    var commandRequiringForegroundOwner: AgentCoreJSONValue { command(requiresForegroundOwner: true) }

    private func command(requiresForegroundOwner: Bool) -> AgentCoreJSONValue {
        var input: [String: AgentCoreJSONValue] = [
            "conversation_id": .string(conversationID), "run_id": .string(runID),
            "transition_id": .string(transitionID),
            "invocation_config_digest": .string(invocationConfigDigest),
            "committed_at_ms": .signedInteger(committedAtMs),
            "submission": .object(["type": .string("interrupt"),
                "cancellation_id": .string(cancellationID), "reason": .string(reason)]),
        ]
        if requiresForegroundOwner { input["expected_current_run_id"] = .string(runID) }
        return .object(["type": .string("reduce_and_commit_active_submission"), "input": .object(input)])
    }
}

nonisolated enum IOSCanonicalAgentApplication {
    static func decodeExactRunInvocation(_ result: AgentCoreJSONValue, conversationID: String,
        runID: String, assistantMessageID: String) throws -> IOSExactRunInvocation {
        let keys: Set<String> = ["conversation_id", "run_id", "assistant_message_id", "invocation_config_digest", "status", "host_invocation", "context_budget",
            "core_session_id", "checkpoint_revision", "checkpoint_event_cursor", "checkpoint_sha256", "remote_tool_plan"]
        guard case .object(let value) = result, Set(value.keys).subtracting(["recovery_context"]) == keys,
              value.string("conversation_id") == conversationID,
              value.string("run_id") == runID,
              value.string("assistant_message_id") == assistantMessageID,
              let digest = value.string("invocation_config_digest"), digest.utf8.count == 64,
              digest.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
              let remoteToolPlan = value["remote_tool_plan"],
              remoteToolPlan == .null || { if case .object = remoteToolPlan { return true }; return false }(),
              let status = value.string("status"), !status.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              case .object(let binding)? = value["host_invocation"], !binding.isEmpty,
              case .object(let context)? = value["context_budget"],
              Set(context.keys) == Set(["context_window_tokens", "reserved_output_tokens", "prompt_token_limit", "auto_compact_tokens", "compaction_target_tokens", "auto_compact_percent", "compaction_target_percent"]),
              case .number(let version)? = binding["version"], version.isFinite,
              version >= 1, version <= Double(UInt32.max), version.rounded() == version else {
            throw IOSCanonicalAgentApplicationError.invalidResult("Frozen Run invocation is missing or has invalid identity/shape")
        }
        let proofKeys = ["core_session_id", "checkpoint_revision", "checkpoint_event_cursor", "checkpoint_sha256"]
        let hasCheckpoint = !proofKeys.allSatisfy { value[$0] == .null }
        let coreSessionID = value.string("core_session_id")
        let checkpointRevision = value.iosInt64("checkpoint_revision")
        let checkpointEventCursor = value.iosInt64("checkpoint_event_cursor")
        let checkpointSHA256 = value.string("checkpoint_sha256")
        if hasCheckpoint {
            guard let coreSessionID, !coreSessionID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  let checkpointRevision, checkpointRevision >= 0,
                  let checkpointEventCursor, checkpointEventCursor >= 0,
                  let checkpointSHA256, checkpointSHA256.utf8.count == 64,
                  checkpointSHA256.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
                throw IOSCanonicalAgentApplicationError.invalidResult("Exact Run checkpoint witness is partial or malformed")
            }
        }
        return IOSExactRunInvocation(conversationID: conversationID,
            runID: runID, assistantMessageID: assistantMessageID,
            invocationConfigDigest: digest, status: status, hostInvocation: .object(binding), contextBudget: .object(context), remoteToolPlan: remoteToolPlan,
            coreSessionID: coreSessionID, checkpointRevision: checkpointRevision,
            checkpointEventCursor: checkpointEventCursor, checkpointSHA256: checkpointSHA256, recoveryContext: value["recovery_context"])
    }
}

nonisolated struct IOSMemoryWorkerRunReport: Equatable, Sendable {
    var attempted = 0
    var completed = 0
    var retryScheduled = 0

    static func + (lhs: Self, rhs: Self) -> Self {
        Self(
            attempted: lhs.attempted + rhs.attempted,
            completed: lhs.completed + rhs.completed,
            retryScheduled: lhs.retryScheduled + rhs.retryScheduled
        )
    }
}

nonisolated final class IOSCanonicalMemoryWorkerService: @unchecked Sendable {
    private let store: any IOSAgentApplicationCommandStore

    init(store: any IOSAgentApplicationCommandStore) {
        self.store = store
    }

    func hasClaimableJobs(conversationID: String) throws -> Bool {
        guard !conversationID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw AgentCoreRuntimeError.core("A conversation ID is required for Memory Workers.")
        }
        let query = try store.executeAgentCommand(.object([
            "type": .string("query_claimable_memory_jobs"),
            "input": .object([
                "conversation_id": .string(conversationID),
                "now_epoch_ms": .number(Double(Self.nowMilliseconds())),
            ]),
        ]))
        guard case .array(let jobs) = query else {
            throw AgentCoreRuntimeError.core("Application returned an invalid Memory Worker queue.")
        }
        return !jobs.isEmpty
    }

    func run(
        conversationID: String,
        coreConfig: AgentCoreJSONValue,
        modelClient: any LLMClient,
        maximumJobCount: Int = 2
    ) async throws -> Int {
        try await runReport(
            conversationID: conversationID,
            coreConfig: coreConfig,
            modelClient: modelClient,
            maximumJobCount: maximumJobCount
        ).completed
    }

    func runReport(
        conversationID: String,
        coreConfig: AgentCoreJSONValue,
        modelClient: any LLMClient,
        maximumJobCount: Int = 2
    ) async throws -> IOSMemoryWorkerRunReport {
        guard !conversationID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw AgentCoreRuntimeError.core("A conversation ID is required for Memory Workers.")
        }
        guard maximumJobCount > 0 else { return IOSMemoryWorkerRunReport() }
        let query = try store.executeAgentCommand(.object([
            "type": .string("query_claimable_memory_jobs"),
            "input": .object([
                "conversation_id": .string(conversationID),
                "now_epoch_ms": .number(Double(Self.nowMilliseconds())),
            ]),
        ]))
        guard case .array(let jobs) = query else {
            throw AgentCoreRuntimeError.core("Application returned an invalid Memory Worker queue.")
        }
        let workerID = "ios-memory-worker-\(UUID().uuidString.lowercased())"
        var report = IOSMemoryWorkerRunReport()
        for value in jobs.prefix(maximumJobCount) {
            guard case .object(let job) = value,
                  case .string(let jobID)? = job["id"],
                  !jobID.isEmpty else {
                throw AgentCoreRuntimeError.core("Core returned a Memory job without an id.")
            }
            let ownershipToken = UUID().uuidString.lowercased()
            let claimedAt = Self.nowMilliseconds()
            report.attempted += 1
            try commit(conversationID: conversationID, coreConfig: coreConfig, submission: .object([
                "type": .string("claim_memory_worker"),
                "operation_id": .string("ios-memory-claim-\(UUID().uuidString.lowercased())"),
                "job_id": .string(jobID),
                "worker_id": .string(workerID),
                "ownership_token": .string(ownershipToken),
                "now_epoch_ms": .number(Double(claimedAt)),
                "lease_until_epoch_ms": .number(Double(claimedAt + Self.leaseMilliseconds)),
            ]))
            do {
                let plan = try store.executeAgentCommand(.object([
                    "type": .string("build_memory_worker_plan"),
                    "input": .object([
                        "conversation_id": .string(conversationID),
                        "job_id": .string(jobID),
                    ]),
                ]))
                guard case .object(let planObject) = plan,
                      case .string(let watermark)? = planObject["input_watermark"] else {
                    throw AgentCoreRuntimeError.core("Core returned an invalid Memory Worker plan.")
                }
                let output = try await executePlan(
                    conversationID: conversationID,
                    coreConfig: coreConfig,
                    jobID: jobID,
                    ownershipToken: ownershipToken,
                    plan: plan,
                    modelClient: modelClient
                )
                try commit(conversationID: conversationID, coreConfig: coreConfig, submission: .object([
                    "type": .string("memory_worker_completed"),
                    "operation_id": .string("ios-memory-complete-\(UUID().uuidString.lowercased())"),
                    "job_id": .string(jobID),
                    "ownership_token": .string(ownershipToken),
                    "now_epoch_ms": .number(Double(Self.nowMilliseconds())),
                    "completion_watermark": .string(watermark),
                    "output": output,
                ]))
                report.completed += 1
            } catch {
                if error is CancellationError { throw error }
                try commit(conversationID: conversationID, coreConfig: coreConfig, submission: .object([
                    "type": .string("memory_worker_failed"),
                    "operation_id": .string("ios-memory-fail-\(UUID().uuidString.lowercased())"),
                    "job_id": .string(jobID),
                    "ownership_token": .string(ownershipToken),
                    "now_epoch_ms": .number(Double(Self.nowMilliseconds())),
                    "retry_after_ms": .number(Double(Self.retryMilliseconds)),
                    "max_retry_count": .number(Double(Self.maximumRetryCount)),
                    "error": .string(error.localizedDescription),
                ]))
                report.retryScheduled += 1
            }
        }
        return report
    }

    private func executePlan(
        conversationID: String,
        coreConfig: AgentCoreJSONValue,
        jobID: String,
        ownershipToken: String,
        plan: AgentCoreJSONValue,
        modelClient: any LLMClient
    ) async throws -> AgentCoreJSONValue {
        try await withThrowingTaskGroup(of: AgentCoreJSONValue?.self) { group in
            group.addTask {
                try await Self.executeMemoryPlan(plan: plan, client: modelClient)
            }
            group.addTask { [self] in
                while !Task.isCancelled {
                    try await Task.sleep(nanoseconds: Self.heartbeatNanoseconds)
                    try Task.checkCancellation()
                    let now = Self.nowMilliseconds()
                    try commit(conversationID: conversationID, coreConfig: coreConfig, submission: .object([
                        "type": .string("heartbeat_memory_worker"),
                        "operation_id": .string("ios-memory-heartbeat-\(UUID().uuidString.lowercased())"),
                        "job_id": .string(jobID),
                        "ownership_token": .string(ownershipToken),
                        "now_epoch_ms": .number(Double(now)),
                        "lease_until_epoch_ms": .number(Double(now + Self.leaseMilliseconds)),
                    ]))
                }
                return nil
            }
            guard let first = try await group.next(), let output = first else {
                group.cancelAll()
                throw AgentCoreRuntimeError.core("Memory Worker returned no structured output.")
            }
            group.cancelAll()
            return output
        }
    }

    @MainActor
    private static func executeMemoryPlan(
        plan: AgentCoreJSONValue,
        client: any LLMClient
    ) async throws -> AgentCoreJSONValue {
        guard case .object(let object) = plan,
              case .string(let systemInstructions) = object["system_instructions"],
              let modelInput = object["model_input"],
              let responseSchema = object["response_schema"] else {
            throw AgentCoreRuntimeError.core("Core returned an invalid Memory Worker plan.")
        }
        let encoder = JSONEncoder()
        let inputText = (try? String(data: encoder.encode(modelInput), encoding: .utf8)) ?? "{}"
        let schemaText = (try? String(data: encoder.encode(responseSchema), encoding: .utf8)) ?? "{}"
        let systemPrompt = """
        \(systemInstructions)

        Return ONLY a single valid JSON object conforming to this JSON Schema (no markdown fences, no commentary):
        \(schemaText)
        """
        let rawReply = try await client.chat(
            message: inputText,
            systemPrompt: systemPrompt,
            enableThinking: false,
            timeout: nil
        )
        let trimmed = rawReply.trimmingCharacters(in: .whitespacesAndNewlines)
        let jsonString: String
        if let start = trimmed.firstIndex(of: "{"), let end = trimmed.lastIndex(of: "}") {
            jsonString = String(trimmed[start...end])
        } else {
            jsonString = trimmed
        }
        guard let data = jsonString.data(using: .utf8),
              let decoded = try? JSONDecoder().decode(AgentCoreJSONValue.self, from: data),
              case .object = decoded else {
            throw AgentCoreRuntimeError.core("Memory Worker returned invalid JSON output.")
        }
        return decoded
    }

    private func commit(
        conversationID: String,
        coreConfig: AgentCoreJSONValue,
        submission: AgentCoreJSONValue
    ) throws {
        _ = try store.executeAgentCommand(.object([
            "type": .string("reduce_and_commit_idle_submission"),
            "input": .object([
                "conversation_id": .string(conversationID),
                "core_config": coreConfig,
                "submission": submission,
                "committed_at_ms": .number(Double(Self.nowMilliseconds())),
            ]),
        ]))
    }

    private static func nowMilliseconds() -> Int64 {
        Int64(Date().timeIntervalSince1970 * 1_000)
    }

    private static let leaseMilliseconds: Int64 = 15 * 60 * 1_000
    private static let heartbeatNanoseconds: UInt64 = 5 * 60 * 1_000_000_000
    private static let retryMilliseconds: Int64 = 60 * 1_000
    private static let maximumRetryCount: Int64 = 3
}

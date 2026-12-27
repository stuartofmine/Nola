// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Defines the typed macOS Application boundary for automation definitions and runs.

import Foundation

nonisolated struct MacCanonicalAutomation: Codable, Equatable, Sendable {
    let id: String
    let name: String
    let scheduleFormat: String
    let enabled: Bool
    let revision: Int64
    let executionSpec: MacAutomationDefinitionSpec
    let metadataJSON: String
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let deletedAtMs: Int64?

    private enum CodingKeys: String, CodingKey {
        case id, name, enabled, revision
        case executionSpec = "execution_spec"
        case scheduleFormat = "schedule_format"
        case metadataJSON = "metadata_json"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
        case deletedAtMs = "deleted_at_ms"
    }
}

nonisolated struct MacCanonicalAutomationInput: Codable, Equatable, Sendable {
    let id: String
    let name: String
    let scheduleFormat: String
    let enabled: Bool
    let revision: Int64
    let executionSpec: MacAutomationDefinitionSpec
    let metadataJSON: String
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let deletedAtMs: Int64?
}

typealias MacAutomationExecutionSpec = AppleAutomationExecutionSpec
typealias MacAutomationExecutionScope = AppleAutomationExecutionScope

nonisolated enum MacAutomationDefinitionSpec: Codable, Equatable, Sendable {
    case agent(MacAutomationExecutionSpec)
    case userTask(MacCanonicalJSONValue)
    enum CodingKeys: String, CodingKey { case kind, spec, task }
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(String.self, forKey: .kind) {
        case "agent": self = .agent(try fields.decode(MacAutomationExecutionSpec.self, forKey: .spec))
        case "user_task": self = .userTask(try fields.decode(MacCanonicalJSONValue.self, forKey: .task))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: fields, debugDescription: "Unknown automation definition kind")
        }
    }
    func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .agent(let spec):
            try fields.encode("agent", forKey: .kind)
            try fields.encode(spec, forKey: .spec)
        case .userTask(let task):
            try fields.encode("user_task", forKey: .kind)
            try fields.encode(task, forKey: .task)
        }
    }
}

nonisolated struct MacCanonicalReconcileAutomationsInput: Codable, Equatable, Sendable {
    let inputs: [MacCanonicalAutomationInput]
    let reconciledAtMs: Int64
}

/// Typed Application use cases required by automation scheduling and presentation.
/// Implementations translate these values to the wire protocol; callers never
/// construct generic command envelopes or access the canonical Store directly.
nonisolated protocol MacAutomationApplicationClient: Sendable {
    func upsertAutomation(_ input: MacCanonicalAutomationInput) throws -> MacCanonicalAutomation
    func reconcileAutomations(
        _ input: MacCanonicalReconcileAutomationsInput
    ) throws -> [MacCanonicalAutomation]
    func updateCoreAutomation(id: String, fields: [String: MacCanonicalJSONValue]) throws
    func authorizeCoreAutomation(id: String, approvedCapabilities: [String]?, isScript: Bool) throws
    func setCoreAutomationEnabled(id: String, enabled: Bool) throws
    func deleteCoreAutomation(id: String) throws
    func listAutomations() throws -> [MacCanonicalAutomation]
    func enqueueAutomationRun(
        _ input: MacCanonicalAutomationRun
    ) throws -> MacCanonicalAutomationRun
    func claimAutomationRun(
        id: String,
        workerID: String,
        leaseToken: String,
        nowMs: Int64,
        leaseUntilMs: Int64
    ) throws -> Bool
    func heartbeatAutomationRun(
        id: String,
        leaseToken: String,
        nowMs: Int64,
        leaseUntilMs: Int64
    ) throws -> Bool
    func observeAutomationExecution(occurrenceID: String) throws -> MacAutomationExecutionObservation
    func listPendingAutomationExecutions(afterOccurrenceID: String?, limit: Int) throws -> [String]
    func reconcileAutomationExecution(occurrenceID: String, reconciledAtMs: Int64) throws -> MacAutomationExecutionReceipt?
    func observeAutomationWorker(lease: MacAutomationExecutionLease, observation: MacAutomationWorkerObservation, observedAtMs: Int64) throws -> Bool
    func ackAutomationNotification(occurrenceID: String, notificationID: String, deliveredAtMs: Int64) throws -> Bool
    func loadAutomationRun(id: String) throws -> MacCanonicalAutomationRun?
    func listAutomationRuns(
        automationID: String?,
        limit: Int
    ) throws -> [MacCanonicalAutomationRun]
}

typealias MacAutomationExecutionLease = AppleAutomationExecutionLease

/// In-process admission input to the shared Host. Never a separate recovery record.
nonisolated struct MacAutomationHostAdmission: Sendable {
    let lease: MacAutomationExecutionLease
    let spec: MacAutomationExecutionSpec
    let artifacts: Data
}

typealias MacAutomationExecutionIdentity = AppleAutomationExecutionIdentity

typealias MacAutomationExecutionBinding = AppleAutomationExecutionBinding

typealias MacAutomationExecutionObservation = AppleAutomationExecutionObservation
typealias MacAutomationWorkerObservation = AppleAutomationWorkerObservation
typealias MacCanonicalAutomationRun = AppleCanonicalAutomationRun
typealias MacAutomationExecutionReceipt = AppleAutomationExecutionReceipt<AppleCoreJSONValue>
typealias MacAutomationExecutionPhase = AppleAutomationExecutionPhase

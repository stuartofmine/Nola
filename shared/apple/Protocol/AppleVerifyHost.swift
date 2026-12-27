// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

nonisolated struct AppleVerifyNodeItem: Decodable, Identifiable, Equatable, Sendable {
    let node_id: String
    let os: String
    let capabilities: [String]?
    let task_scope: String?
    let model_source: String?
    let max_slots: Int
    let busy_slots: Int
    let online: Bool
    let invoked: Bool
    var id: String { node_id }
}

nonisolated struct AppleVerifyHostInfo: Decodable, Equatable, Sendable {
    let os: String
    let invoked: Bool
    let active_runs: Int
    let online_nodes: Int
    let total_nodes: Int
    let busy_nodes: Int?
    let sharing: Bool?
    let has_activity: Bool?

    var isSharing: Bool { sharing ?? (online_nodes > 0) }
    var hasActivity: Bool { has_activity ?? (invoked || (busy_nodes ?? 0) > 0) }
}

nonisolated struct AppleVerifyNodesPayload: Decodable, Equatable, Sendable {
    let ok: Bool
    let host: AppleVerifyHostInfo
    let nodes: [AppleVerifyNodeItem]
}

nonisolated struct AppleVerifyRunSummary: Decodable, Identifiable, Equatable, Sendable {
    struct Run: Decodable, Equatable, Sendable {
        let run_id: String
        let conversation_id: String
        let epoch: Int
        let snapshot_oid: String
        let phase: String
        let repo_root: String?
        let sandbox_path: String?

        // Model-only runs have no repository snapshot. The raw empty OID is
        // still part of a cancellation's optimistic concurrency check.
        var snapshotID: String? { snapshot_oid.isEmpty ? nil : snapshot_oid }
        var requiresApproval: Bool { phase == "AWAITING_APPROVAL" && snapshotID != nil }

        func belongs(to owner: String) -> Bool {
            AppleRemoteHostAPI.sameOwner(conversation_id, owner)
        }
    }
    struct Approval: Decodable, Equatable, Sendable {
        let run_id: String
        let epoch: Int
        let expected_oid: String
        let action: String
        let verified_ref: String?
    }
    struct Job: Decodable, Identifiable, Equatable, Sendable {
        let job_id: String
        let run_id: String?
        let target_cap: String?
        let touch_paths: [String]?
        let epoch: Int
        let target_os: String
        let subtask_id: String
        let status: String
        let verify_check_number: Int?
        let waiting_for_coordinator: Bool?
        let command: String?
        let goal: String?
        let mode: String?
        let access: String?
        let assignment: AppleTaskAssignment?
        let model_source: String?
        let claimed_by_node_id: String?
        let summary: String?
        var id: String { job_id }
        var waitingForCoordinator: Bool { status == "running" && waiting_for_coordinator == true }
        var statusKey: String {
            if waitingForCoordinator { return "job.waitingForCoordinator" }
            switch status {
            case "running", "completed", "queued": return "job." + status
            case "failed", "cancelled": return "phase." + status.uppercased()
            default: return "pending"
            }
        }
        var title: String {
            [command, goal].compactMap { $0 }.first { !$0.isEmpty } ?? subtask_id
        }

        private var platform: String? {
            target_os.lowercased() == "any" ? nil : appleVerifyOSName(target_os)
        }
        func heading(_ labels: AppleWorkerText) -> String {
            assignment?.displayName ?? platform ?? labels("title")
        }
        func assignmentDetail(_ labels: AppleWorkerText) -> String? {
            labels.assignmentDetail(assignment, check: verify_check_number,
                                    claimedBy: claimed_by_node_id, modelSource: model_source,
                                    platform: assignment?.displayName == nil ? nil : platform)
        }
    }
    let run: Run
    let jobs: [Job]
    let approvals: [Approval]
    var id: String { run.run_id }
    var currentJobs: [Job] { jobs.filter { $0.epoch == run.epoch } }
    var showsJobStatus: Bool {
        let current = currentJobs
        // For a single assignment the run header already says which device action we await.
        return current.count != 1 || current.first?.assignment == nil || statusKey != "awaitingClaim"
    }
    var statusKey: String {
        let current = currentJobs
        switch run.phase {
        case "CODING" where current.isEmpty: return "notDispatched"
        case "VERIFYING" where current.contains(where: \.waitingForCoordinator):
            return "job.waitingForCoordinator"
        case "VERIFYING" where !current.isEmpty && current.allSatisfy({ $0.status == "queued" }):
            return "awaitingClaim"
        case "CODING" where current.allSatisfy({ $0.mode == "agent_loop" && $0.access == "read_only" && $0.status == "completed" }):
            return run.snapshotID == nil ? "job.completed" : "reviewDone"
        case "CODING", "VERIFYING", "AWAITING_APPROVAL", "APPROVED", "FAILED", "CANCELLED", "FIXING":
            return "phase." + run.phase
        default: return "pending"
        }
    }
    var verifiedBranch: String? {
        guard let snapshotID = run.snapshotID else { return nil }
        return approvals.first { $0.epoch == run.epoch && $0.expected_oid == snapshotID && $0.action == "APPROVE" }?.verified_ref
    }
}

nonisolated enum AppleVerifyHostAPI {
    #if os(macOS)
    private static let actorName = "macos-client"
    #else
    private static let actorName = "ios-client"
    #endif

    private struct RunsPayload: Decodable {
        let ok: Bool
        let runs: [AppleVerifyRunSummary]
    }

    private struct Receipt: Decodable {
        let ok: Bool
        let approval: AppleVerifyRunSummary.Approval
        let run: AppleVerifyRunSummary.Run
    }

    enum Decision: String, Sendable {
        case approve = "APPROVE"
        case requestChanges = "REQUEST_CHANGES"
    }

    static func fetchNodes(_ client: AppleRemoteHostEndpoint) async throws -> AppleVerifyNodesPayload {
        let payload = try await AppleRemoteHostHTTP.sendDecodable(
            AppleVerifyNodesPayload.self, endpoint: client, url: client.url(path: "verify/nodes"), timeout: 12
        )
        guard payload.ok, Set(payload.nodes.map(\.id)).count == payload.nodes.count else {
            throw URLError(.badServerResponse)
        }
        return payload
    }

    static func fetchRuns(_ client: AppleRemoteHostEndpoint, owner: String) async throws -> [AppleVerifyRunSummary] {
        guard !owner.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return [] }
        let url = client.url(path: "verify/runs").appending(queryItems: [URLQueryItem(name: "conversation_id", value: owner)])
        let payload = try await AppleRemoteHostHTTP.sendDecodable(
            RunsPayload.self, endpoint: client, url: url, timeout: 12
        )
        guard payload.ok, Set(payload.runs.map(\.id)).count == payload.runs.count,
              payload.runs.allSatisfy({ entry in
                  entry.run.belongs(to: owner) && Set(entry.jobs.map(\.id)).count == entry.jobs.count
                      && entry.jobs.allSatisfy { $0.run_id == nil || $0.run_id == entry.id }
                      && entry.approvals.allSatisfy { $0.run_id == entry.id }
              }) else { throw URLError(.badServerResponse) }
        return payload.runs
    }

    static func decide(_ client: AppleRemoteHostEndpoint, owner: String, run: AppleVerifyRunSummary.Run, action: Decision) async throws {
        guard !owner.isEmpty, run.belongs(to: owner), run.requiresApproval,
              !run.run_id.isEmpty, run.epoch > 0, run.epoch < Int.max,
              run.run_id.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" }) else {
            throw URLError(.badServerResponse)
        }
        let response = try await AppleRemoteHostHTTP.sendDecodable(
            Receipt.self, endpoint: client, url: client.url(path: "verify/runs/\(run.run_id)/approve"),
            method: "POST", timeout: 15, jsonBody: [
                "epoch": run.epoch, "oid": run.snapshot_oid, "action": action.rawValue, "actor": actorName
            ], encryptBody: true
        )
        let approval = response.approval
        guard response.ok, response.run.belongs(to: owner), response.run.run_id == run.run_id,
              approval.run_id == run.run_id, approval.epoch == run.epoch, approval.expected_oid == run.snapshot_oid,
              approval.action == action.rawValue, response.run.snapshot_oid == run.snapshot_oid,
              response.run.phase == (action == .approve ? "APPROVED" : "CODING"),
              response.run.epoch == (action == .approve ? run.epoch : run.epoch + 1)
        else { throw URLError(.badServerResponse) }
    }
}

nonisolated func appleVerifyOSName(_ os: String) -> String {
    switch os.lowercased() {
    case "macos": "macOS"
    case "windows": "Windows"
    case "linux": "Linux"
    default: os
    }
}

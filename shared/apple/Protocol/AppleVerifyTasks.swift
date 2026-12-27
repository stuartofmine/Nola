// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// A target is a capability group, never a promise that a particular device will
/// claim a job. Only display members advertised by the selected host.
nonisolated struct AppleVerifyDestination: Identifiable, Sendable, Equatable {
    struct ID: Hashable, Sendable {
        let os: String
        let capability: String
    }
    struct Member: Equatable, Sendable {
        let name: String
        let source: String?
    }
    let id: ID
    let members: [Member]

    static func options(_ nodes: [AppleVerifyNodeItem], forModel: Bool) -> [Self] {
        var groups = [ID: [Member]]()
        var wildcard = [String: [Member]]()
        for node in nodes where node.online {
            let scope = node.task_scope ?? (node.os == "windows" ? "models" : "all")
            guard scope == "all" || scope == (forModel ? "models" : "commands") else { continue }
            let member = Member(name: node.id, source: forModel ? node.model_source : nil)
            for cap in Set(node.capabilities ?? []) where !cap.isEmpty {
                let key = ID(os: node.os, capability: cap)
                groups[key, default: []].append(member)
                if cap == "*" { wildcard[node.os, default: []].append(member) }
            }
        }
        return groups.map { key, pool in
            var members = pool
            for member in wildcard[key.os] ?? [] where !members.contains(member) { members.append(member) }
            return Self(id: key, members: members.sorted { $0.name < $1.name })
        }.sorted { ($0.id.os, $0.id.capability) < ($1.id.os, $1.id.capability) }
    }
}

nonisolated struct AppleReadOnlyTask: Sendable, Equatable {
    enum Work: Equatable, Sendable {
        case review(String, files: [String])
        case command(String)

        var isModel: Bool {
            if case .review = self { return true }
            return false
        }
    }
    let owner: String
    let repository: String
    let destination: AppleVerifyDestination
    let work: Work

    static func fileIssue(_ files: [String]) -> String? {
        guard (1...16).contains(files.count) else { return "pathLimit" }
        for file in files {
            let path = file.replacingOccurrences(of: "\\", with: "/")
            let parts = path.split(separator: "/")
            if path.hasPrefix("/") || path.contains("\0") || path.utf8.dropFirst().first == 58
                || parts.contains("..") || !parts.contains(where: { $0 != "." }) {
                return "invalidPaths"
            }
        }
        return nil
    }
}

extension AppleVerifyHostAPI {
    enum TaskError: Error {
        case changed, invalidTask, invalidReceipt
        case projectChanged(String), projectUnavailable
    }

    private struct DispatchReceipt: Decodable {
        let ok: Bool
        let run: AppleVerifyRunSummary.Run
        let jobs: [AppleVerifyRunSummary.Job]
    }
    private struct CancelReceipt: Decodable {
        let ok: Bool
        let run: AppleVerifyRunSummary.Run
    }

    /// Check the membership and model source again after the confirmation screen.
    /// Scheduling, leases, the repository preflight and the snapshot stay in Core.
    static func dispatch(
        _ client: AppleRemoteHostEndpoint, task: AppleReadOnlyTask, checkProject: Bool
    ) async throws -> AppleVerifyRunSummary {
        let group = task.destination
        let key = group.id
        let subtask = "\(key.os)-\(key.capability)-1"
        guard !task.owner.isEmpty, !task.repository.isEmpty, !group.members.isEmpty else { throw TaskError.invalidTask }
        let mode = task.work.isModel ? "agent_loop" : "deterministic_job"
        var spec: [String: Any] = [
            "subtask_id": subtask, "target_os": key.os, "target_cap": key.capability,
            "access": "read_only", "mode": mode
        ]
        switch task.work {
        case let .review(goal, files):
            guard !goal.isEmpty, AppleReadOnlyTask.fileIssue(files) == nil else { throw TaskError.invalidTask }
            spec["goal"] = goal
            spec["touch_paths"] = files
            spec["max_steps"] = 1
        case let .command(command):
            guard !command.isEmpty, command != "true" else { throw TaskError.invalidTask }
            spec["command"] = command
        }
        let nodes = try await fetchNodes(client).nodes
        guard AppleVerifyDestination.options(nodes, forModel: task.work.isModel).contains(group) else {
            throw TaskError.changed
        }
        if checkProject {
            let current: String
            do { current = try await AppleRemoteHostAPI.conversationWorkspace(client, owner: task.owner) }
            catch { throw TaskError.projectUnavailable }
            guard current == task.repository else { throw TaskError.projectChanged(current) }
        }
        try Task.checkCancellation()
        let receipt = try await AppleRemoteHostHTTP.sendDecodable(
            DispatchReceipt.self, endpoint: client, url: client.url(path: "verify/runs"),
            method: "POST", timeout: 90, jsonBody: [
                "conversation_id": task.owner, "repo_root": task.repository, "specs": [spec]
            ], encryptBody: true, preserveErrorCode: true
        )
        let run = receipt.run
        guard receipt.ok, run.belongs(to: task.owner), !run.run_id.isEmpty, !run.snapshot_oid.isEmpty,
              run.repo_root == task.repository, receipt.jobs.count == 1, let job = receipt.jobs.first,
              !job.id.isEmpty, job.run_id == run.run_id, job.epoch == run.epoch,
              job.target_os == key.os, job.target_cap == key.capability, job.subtask_id == subtask,
              job.mode == mode, job.access == "read_only" else { throw TaskError.invalidReceipt }
        switch task.work {
        case let .review(goal, files):
            guard job.goal == goal, job.touch_paths == files, job.command == nil else { throw TaskError.invalidReceipt }
        case let .command(command):
            guard job.command == command else { throw TaskError.invalidReceipt }
        }
        return AppleVerifyRunSummary(run: run, jobs: receipt.jobs, approvals: [])
    }

    static func cancel(_ client: AppleRemoteHostEndpoint, owner: String, run: AppleVerifyRunSummary.Run) async throws {
        guard !owner.isEmpty, run.belongs(to: owner), ["VERIFYING", "FIXING"].contains(run.phase),
              !run.run_id.isEmpty, run.run_id.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" }) else {
            throw TaskError.invalidTask
        }
        let current = try await fetchRuns(client, owner: owner)
        guard current.contains(where: { $0.run == run }) else { throw TaskError.changed }
        try Task.checkCancellation()
        let result = try await AppleRemoteHostHTTP.sendDecodable(
            CancelReceipt.self, endpoint: client, url: client.url(path: "verify/runs/\(run.run_id)/cancel"),
            method: "POST", timeout: 15, jsonBody: [
                "conversation_id": run.conversation_id, "epoch": run.epoch,
                "oid": run.snapshot_oid, "phase": run.phase
            ], encryptBody: true
        )
        guard result.ok, result.run.belongs(to: owner), result.run.run_id == run.run_id,
              result.run.epoch == run.epoch, result.run.snapshot_oid == run.snapshot_oid,
              result.run.phase == "CANCELLED" else { throw TaskError.invalidReceipt }
    }
}

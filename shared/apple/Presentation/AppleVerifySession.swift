// SPDX-License-Identifier: Apache-2.0
import Foundation
import Observation

extension AppleWorkerText {
    func destinationTitle(_ group: AppleVerifyDestination) -> String {
        let capability = group.id.capability
        let name = ["default", "gui", "headless"].contains(capability) ? self(capability + "Cap") : capability
        return [appleVerifyOSName(group.id.os), name].joined(separator: " · ")
    }

    func memberNames(_ group: AppleVerifyDestination) -> String {
        group.members.map { member in
            guard let source = member.source, ["host", "delegated", "worker"].contains(source) else { return member.name }
            return member.name + " · " + self(source + "Model")
        }.joined(separator: "\n")
    }
}

nonisolated struct AppleVerifyDecision: Identifiable {
    let run: AppleVerifyRunSummary.Run
    let action: AppleVerifyHostAPI.Decision?
    var id: String { run.run_id }
    var titleKey: String {
        action == nil ? "cancelQuestion" : action == .approve ? "approveBtn" : "requestChangesBtn"
    }
    var detailKey: String {
        action == nil ? "stopNotice" : action == .approve ? "reviewNote" : "changesNotice"
    }
}

/// Presentation for one conversation on one host. Job status always comes
/// from a verified Core receipt or a fresh conversation-scoped read.
@MainActor @Observable
final class AppleVerifySession: Identifiable {
    let id = UUID()
    let client: AppleRemoteHostEndpoint
    let owner: String
    private let followsConversation: Bool
    private(set) var repository: String
    private(set) var nodes: AppleVerifyNodesPayload?
    private(set) var runs: [AppleVerifyRunSummary]?
    private(set) var refreshing = false
    private(set) var submitting = false
    private(set) var nodesFailed = false
    private(set) var runsFailed = false
    private(set) var issue: String?
    private(set) var confirmation: AppleReadOnlyTask?
    @ObservationIgnored private var revision = 0
    @ObservationIgnored private var choseInitialKind = false

    var showingHistory = false
    var forModel = true
    var goal = ""
    var command = ""
    var fileText = ""
    var selection: AppleVerifyDestination.ID?
    var selectedRun: String?

    init(client: AppleRemoteHostEndpoint, owner: String, repository: String? = nil) {
        self.client = client
        self.owner = owner
        followsConversation = repository == nil
        self.repository = repository ?? ""
    }

    var active: Bool { runs?.contains { ["VERIFYING", "FIXING"].contains($0.run.phase) } == true }
    var shouldReload: Bool { issue == "actionError" || issue == "stale" || issue == "projectUnavailable" }
    var options: [AppleVerifyDestination] { AppleVerifyDestination.options(nodes?.nodes ?? [], forModel: forModel) }
    var target: AppleVerifyDestination? {
        let choices = options
        if let selection { return choices.first { $0.id == selection } }
        return choices.count == 1 ? choices.first : nil
    }
    var files: [String] {
        fileText.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }
    var prompt: String { (forModel ? goal : command).trimmingCharacters(in: .whitespacesAndNewlines) }
    var missing: String? {
        if repository.isEmpty { return "requireGit" }
        if nodesFailed { return "unavailable" }
        if runsFailed { return "runsUnavailable" }
        if nodes?.host.online_nodes == 0 { return "noNodes" }
        if options.isEmpty { return "noMatch" }
        if target == nil { return "selectTarget" }
        if forModel {
            if prompt.isEmpty { return "enterGoal" }
            return AppleReadOnlyTask.fileIssue(files)
        }
        return prompt.isEmpty || prompt == "true" ? "enterCommand" : nil
    }

    func setRepository(_ path: String) {
        guard !followsConversation, !submitting, repository != path else { return }
        repository = path
        confirmation = nil
        issue = nil
    }

    func review() {
        guard !submitting, !shouldReload, missing == nil, let target else { return }
        issue = nil
        confirmation = AppleReadOnlyTask(
            owner: owner, repository: repository, destination: target,
            work: forModel ? .review(prompt, files: files) : .command(prompt)
        )
    }

    func edit() {
        guard !submitting else { return }
        confirmation = nil
        if !shouldReload { issue = nil }
    }

    func refresh(manual: Bool = false) async {
        guard !submitting, !refreshing || manual else { return }
        revision += 1
        let current = revision
        refreshing = true
        defer { if revision == current { refreshing = false } }
        do {
            let snapshot = try await AppleVerifyHostAPI.fetchNodes(client)
            guard !Task.isCancelled, current == revision else { return }
            if nodes != snapshot { nodes = snapshot }
            if !choseInitialKind, snapshot.host.online_nodes > 0 {
                if goal.isEmpty, command.isEmpty, fileText.isEmpty, selection == nil, confirmation == nil {
                    forModel = !AppleVerifyDestination.options(snapshot.nodes, forModel: true).isEmpty
                }
                choseInitialKind = true
            }
            nodesFailed = false
            if let confirmation, !options.contains(confirmation.destination) {
                self.confirmation = nil
                issue = "targetsChanged"
            }
        } catch {
            guard !Task.isCancelled, current == revision else { return }
            nodesFailed = true
        }
        do {
            let entries = try await AppleVerifyHostAPI.fetchRuns(client, owner: owner)
            guard !Task.isCancelled, current == revision else { return }
            if runs != entries { runs = entries }
            runsFailed = false
            if manual && !nodesFailed && shouldReload { issue = nil }
        } catch {
            guard !Task.isCancelled, current == revision else { return }
            runsFailed = true
        }
        if followsConversation && (manual || repository.isEmpty) {
            do {
                let folder = try await AppleRemoteHostAPI.conversationWorkspace(client, owner: owner)
                guard !Task.isCancelled, current == revision else { return }
                if !repository.isEmpty && folder != repository {
                    confirmation = nil
                    issue = "projectChanged"
                }
                repository = folder
            } catch {
                guard !Task.isCancelled, current == revision else { return }
                confirmation = nil
                issue = "projectUnavailable"
            }
        }
    }

    func send() async {
        guard !submitting, !shouldReload, !nodesFailed, !runsFailed, let confirmation,
              confirmation.owner == owner, confirmation.repository == repository else { return }
        await perform {
            let receipt = try await AppleVerifyHostAPI.dispatch(client, task: confirmation, checkProject: followsConversation)
            runs = [receipt] + (runs ?? []).filter { $0.id != receipt.id }
            selectedRun = receipt.id
            if confirmation.work.isModel { goal = ""; fileText = "" } else { command = "" }
            self.confirmation = nil
            showingHistory = true
        }
    }

    func cancel(_ run: AppleVerifyRunSummary.Run) async {
        guard !runsFailed, !shouldReload, runs?.contains(where: { $0.run == run }) == true else { return }
        await perform { try await AppleVerifyHostAPI.cancel(client, owner: owner, run: run) }
    }

    func decide(_ run: AppleVerifyRunSummary.Run, _ decision: AppleVerifyHostAPI.Decision) async {
        guard !runsFailed, !shouldReload, runs?.contains(where: { $0.run == run }) == true else { return }
        await perform { try await AppleVerifyHostAPI.decide(client, owner: owner, run: run, action: decision) }
    }

    private func perform(_ action: () async throws -> Void) async {
        guard !submitting else { return }
        submitting = true
        revision += 1
        refreshing = false
        issue = nil
        do {
            try await action()
        } catch AppleVerifyHostAPI.TaskError.projectChanged(let path) {
            repository = path
            confirmation = nil
            issue = "projectChanged"
        } catch AppleVerifyHostAPI.TaskError.projectUnavailable {
            confirmation = nil
            issue = "projectUnavailable"
        } catch AppleVerifyHostAPI.TaskError.changed {
            issue = confirmation == nil ? "stale" : "targetsChanged"
            confirmation = nil
        } catch AppleRemoteHostClientError.http(409, _) {
            issue = "stale"
        } catch let error as AppleRemoteHostServiceError where error.status == 400 || error.status == 409 {
            switch error.code {
            case "dirty_workspace", "git_error", "untracked_file_too_large",
                 "cross_platform_preflight_failed", "secret_blocked", "spawn_gate_rejected":
                issue = "error." + error.code
            default: issue = error.status == 409 ? "stale" : "error.spawn_gate_rejected"
            }
            confirmation = nil
        } catch {
            // A write may have succeeded even if the connection dropped. Keep the
            // draft, show host activity and require a fresh read before retrying.
            confirmation = nil
            showingHistory = true
            issue = "actionError"
        }
        submitting = false
        await refresh()
    }
}

#if canImport(SwiftUI)
import SwiftUI

/// The symbol remains legible while only the surrounding arc turns.
struct AppleCollaborationGlyph: View {
    let shared: Bool
    let active: Bool
    var unavailable = false
    @State private var rotating = false

    var body: some View {
        ZStack {
            Image(systemName: unavailable ? "exclamationmark.triangle" : "point.3.connected.trianglepath.dotted")
                .font(.system(size: 14, weight: .medium))
            if active {
                Circle().trim(from: 0.06, to: 0.79)
                    .stroke(style: StrokeStyle(lineWidth: 1.6, lineCap: .round))
                    .rotationEffect(.degrees(rotating ? 360 : 0))
                    .onAppear {
                        withAnimation(.linear(duration: 1.15).repeatForever(autoreverses: false)) { rotating = true }
                    }
                    .onDisappear { rotating = false }
            }
        }
        .frame(width: 24, height: 24)
        .foregroundStyle(unavailable ? Color.orange : shared || active ? Color.accentColor : Color.secondary)
        .accessibilityHidden(true)
    }
}
#endif

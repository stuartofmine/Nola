// SPDX-License-Identifier: AGPL-3.0-only
// Host-wide availability and the current conversation's Core verification runs.

import SwiftUI

nonisolated struct IOSVerifyHostEndpoint: Identifiable, Sendable {
    let id = UUID()
    let client: AppleRemoteHostEndpoint
}

private func iosVerifyOSIcon(_ os: String) -> String {
    switch os.lowercased() {
    case "windows": return "square.grid.2x2.fill"
    case "linux": return "terminal.fill"
    default: return "laptopcomputer"
    }
}

private func iosVerifyOSAccent(_ os: String, dark: Bool) -> Color {
    switch os.lowercased() {
    case "windows": return dark ? Color(red: 56/255, green: 189/255, blue: 248/255) : Color(red: 2/255, green: 132/255, blue: 199/255)
    case "linux": return dark ? Color(red: 52/255, green: 211/255, blue: 153/255) : Color(red: 5/255, green: 150/255, blue: 105/255)
    default: return dark ? Color(red: 165/255, green: 180/255, blue: 252/255) : Color(red: 79/255, green: 70/255, blue: 229/255)
    }
}

struct IOSVerifyNodesStatusIndicator: View {
    let endpoint: IOSVerifyHostEndpoint
    let conversationID: String?
    /// A reply here changes what the computer reports, so it is read again when one starts or ends.
    var replyRunning = false
    var onChooseProject: (() -> Void)? = nil
    @State private var showingSheet = false

    var body: some View {
        IOSVerifyPanel(client: endpoint.client, owner: conversationID ?? "", replyRunning: replyRunning, showingSheet: $showingSheet,
                       onChooseProject: onChooseProject)
            .id(endpoint.id)
            .id(conversationID)
            .onChange(of: endpoint.id) { _, _ in showingSheet = false }
            .onChange(of: conversationID) { _, _ in showingSheet = false }
    }
}

struct IOSVerifyPanel: View {
    let client: AppleRemoteHostEndpoint
    let owner: String
    var replyRunning = false
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorScheme) private var colorScheme
    @State private var status: AppleVerifyNodesPayload?
    @State private var runs: [AppleVerifyRunSummary]?
    @Binding var showingSheet: Bool
    var onChooseProject: (() -> Void)? = nil
    @State private var pickingProject = false
    @State private var showingHostConversations = false
    @State private var openHostSetup = false
    @Environment(\.locale) private var locale
    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }
    @State private var showingPairing = false
    @State private var composing = false
    @State private var draft: AppleVerifySession?
    @State private var decision: AppleVerifyDecision?
    @State private var nodeFailed = false
    @State private var runsFailed = false
    @State private var revision = 0
    @State private var loading = false
    @State private var actionBusy = false
    @State private var actionFailed = false
    @State private var refreshingDecision = false

    private struct PollKey: Equatable {
        let active: Bool
        let expanded: Bool
        let replyRunning: Bool
        let revision: Int
    }

    private var key: PollKey {
        PollKey(active: scenePhase == .active && !actionBusy && !showingPairing && !showingHostConversations && !composing && decision == nil,
                expanded: showingSheet, replyRunning: replyRunning, revision: revision)
    }

    private var isDark: Bool { colorScheme == .dark }

    private var availability: String {
        guard let host = status?.host else { return String(localized: "verify.unavailable") }
        if host.total_nodes == 0 { return String(localized: "verify.no_workers") }
        return String.localizedStringWithFormat(String(localized: "verify.online_count"), host.online_nodes, host.total_nodes)
    }

    // Collaboration icon reflects cross-device host/worker activity only,
    // never ordinary local or single-host conversation generation.
    private var active: Bool { !nodeFailed && status?.host.hasActivity == true }

    private var summary: String {
        if nodeFailed { return String(localized: "verify.unavailable") }
        guard status != nil else { return String(localized: "verify.pending") }
        return workerLabel(active ? "activity" : "sharedHost") + " · " + availability
    }

    var body: some View {
        Button { showingSheet = true } label: {
            HStack(spacing: 5) {
                AppleCollaborationGlyph(shared: status != nil && !nodeFailed, active: active, unavailable: nodeFailed)
                if !nodeFailed, let host = status?.host, host.total_nodes > 0 {
                    Text(verbatim: String(host.online_nodes))
                        .font(.subheadline.monospacedDigit().weight(.semibold))
                }
            }
            .foregroundStyle(nodeFailed ? DesignTokens.warningColor : Color.primary)
            .frame(minWidth: 38, minHeight: 34)
            .padding(.horizontal, 3)
            .glassSurface(in: Capsule())
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("verify.title"))
        .accessibilityValue(Text(verbatim: summary))
        .accessibilityIdentifier("chat.verify.nodes.indicator")
        .task(id: key) { await poll(key) }
        .sheet(isPresented: $showingSheet, onDismiss: {
            runs = nil
            runsFailed = false
            refreshingDecision = false
            if pickingProject {
                pickingProject = false
                onChooseProject?()
            } else if openHostSetup {
                openHostSetup = false
                NotificationCenter.default.post(name: .nolaOpenModelTab, object: IOSModelSetupSection.host,
                                            userInfo: ["connectionsTab": true])
            }
        }) {
            sheetContent
                .presentationDetents(status?.host.online_nodes == 0 ? [.fraction(0.68), .large] : [.large])
                .presentationDragIndicator(.visible)
                .presentationBackground(.ultraThinMaterial)
                .interactiveDismissDisabled(actionBusy)
        }
    }

    private var sheetContent: some View {
        NavigationStack {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    if actionFailed {
                        Label("verify.action_error", systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(DesignTokens.dangerColor).font(.subheadline)
                    }
                    if nodeFailed {
                        Label("verify.unavailable", systemImage: "wifi.exclamationmark")
                            .foregroundStyle(.secondary)
                    }
                    if let status {
                        hostCard(status.host).opacity(nodeFailed ? 0.55 : 1)
                    }
                    IOSHostConversationsEntry { showingHostConversations = true }
                        .padding(14)
                        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
                        .disabled(actionBusy)
                        .accessibilityIdentifier("chat.verify.conversations")
                    if let status {
                        deviceSection(status)
                    } else if !nodeFailed {
                        ProgressView().frame(maxWidth: .infinity)
                    }
                    if !owner.isEmpty {
                        Text("verify.mine").font(.headline).padding(.top, 6)
                        if runsFailed {
                            Label("verify.runs_unavailable", systemImage: "exclamationmark.triangle")
                                .font(.subheadline).foregroundStyle(.secondary)
                        }
                        if let runs {
                            if runs.isEmpty {
                                Text("verify.no_runs").font(.subheadline).foregroundStyle(.secondary)
                            } else {
                                ForEach(runs) { entry in runCard(entry).opacity(runsFailed ? 0.65 : 1) }
                            }
                        } else if !runsFailed {
                            ProgressView().frame(maxWidth: .infinity)
                        }
                    }
                }
                .padding(18)
            }
            .sheet(isPresented: $showingPairing) {
                AppleWorkerPairingSheet(model: AppleWorkerPairing(client: client))
            }
            .sheet(isPresented: $showingHostConversations, onDismiss: {
                if openHostSetup { showingSheet = false }
            }) {
                IOSHostConversationPicker(expectedEndpoint: client.baseURL,
                    expectedHostID: ModelSelectionManager.pairedWebHostIdentity(for: client.baseURL)) {
                    openHostSetup = true
                    showingHostConversations = false
                }
            }
            .sheet(isPresented: $composing, onDismiss: {
                if pickingProject { showingSheet = false }
            }) {
                if let draft {
                    IOSWorkerTaskEditor(session: draft, onChooseProject: onChooseProject == nil ? nil : {
                        pickingProject = true
                        composing = false
                    }) {
                        if let fresh = draft.runs { runs = fresh }
                        runsFailed = draft.runsFailed
                        actionFailed = draft.issue != nil
                        composing = false
                    }
                }
            }
            .confirmationDialog(
                decision.map { workerLabel($0.titleKey) } ?? "",
                isPresented: Binding(get: { decision != nil }, set: { if !$0 { decision = nil } }),
                titleVisibility: .visible, presenting: decision
            ) { request in
                Button(request.action == nil ? workerLabel("cancelRun") : workerLabel(request.titleKey),
                       role: request.action == nil ? .destructive : nil) {
                    decide(request)
                }
                Button(workerLabel("workerCancel"), role: .cancel) {}
            } message: { request in
                let snapshot = request.run.snapshotID.map { workerLabel("snapshot", ["oid": String($0.prefix(12))]) }
                Text(verbatim: [snapshot, request.run.sandbox_path ?? request.run.repo_root, workerLabel(request.detailKey)]
                    .compactMap { $0 }.joined(separator: "\n\n"))
            }
            .navigationTitle("verify.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("common.done") { showingSheet = false }.disabled(actionBusy)
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        revision &+= 1
                        if actionFailed { refreshingDecision = true }
                        actionFailed = false
                    } label: {
                        Label("verify.refresh", systemImage: "arrow.clockwise")
                    }
                    .disabled(loading || actionBusy)
                    .accessibilityIdentifier("chat.verify.refresh")
                }
            }
        }
    }

    private func deviceSection(_ status: AppleVerifyNodesPayload) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if status.nodes.count > 2 {
                DisclosureGroup(availability) {
                    ForEach(status.nodes) { node in nodeRow(node) }
                }
                .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                .font(.headline)
            } else {
                Text(availability).font(.headline)
                if status.nodes.isEmpty {
                    Text("verify.empty").font(.subheadline).foregroundStyle(.primary)
                } else {
                    ForEach(status.nodes) { node in nodeRow(node) }
                }
            }
            if status.host.online_nodes > 0 && !owner.isEmpty {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        newTaskButton.fixedSize(horizontal: true, vertical: false)
                        pairButton
                    }
                    VStack(spacing: 8) { newTaskButton; pairButton }
                }
            } else {
                pairButton
                if owner.isEmpty && status.host.online_nodes > 0 {
                    Text(workerLabel("requireGit")).font(.subheadline).foregroundStyle(.primary)
                }
            }
        }
        .padding(.top, 6)
        .disabled(nodeFailed || actionBusy)
    }

    private var pairButton: some View {
        Button { showingPairing = true } label: {
            Label(workerLabel("deviceSetup"), systemImage: "plus.rectangle.on.rectangle")
                .frame(maxWidth: .infinity, minHeight: 32)
        }
        .buttonStyle(NolaSecondaryButtonStyle())
        .accessibilityIdentifier("worker.pair.open")
    }

    private var newTaskButton: some View {
        Button {
            if draft == nil { draft = AppleVerifySession(client: client, owner: owner) }
            draft?.edit()
            draft?.showingHistory = false
            composing = true
        } label: {
            Label(workerLabel("newTask"), systemImage: "plus")
                .frame(maxWidth: .infinity, minHeight: 32)
        }
        .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 14))
        .accessibilityIdentifier("worker.task.open")
        .disabled(runsFailed || actionFailed || refreshingDecision)
    }

    private func hostCard(_ host: AppleVerifyHostInfo) -> some View {
        HStack(spacing: 12) {
            Image(systemName: iosVerifyOSIcon(host.os))
                .font(.title2)
                .foregroundStyle(iosVerifyOSAccent(host.os, dark: isDark))
                .frame(width: 36)
            VStack(alignment: .leading, spacing: 4) {
                HStack {
                    Text("verify.host").font(.headline)
                    Text(verbatim: appleVerifyOSName(host.os)).font(.caption).foregroundStyle(.secondary)
                }
                Text(host.invoked
                     ? String.localizedStringWithFormat(String(localized: "verify.active"), host.active_runs)
                     : host.hasActivity ? workerLabel("activity") : String(localized: "verify.host_idle"))
                    .font(.subheadline).foregroundStyle(.secondary)
            }
            Spacer()
            Image(systemName: host.invoked ? "bolt.fill" : "checkmark.circle.fill")
                .foregroundStyle(host.invoked ? DesignTokens.warningColor : DesignTokens.successColor)
                .accessibilityHidden(true)
        }
        .padding(14)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: DesignTokens.radius_lg, style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("chat.verify.host")
    }

    private func nodeRow(_ node: AppleVerifyNodeItem) -> some View {
        HStack(spacing: 12) {
            Image(systemName: iosVerifyOSIcon(node.os))
                .foregroundStyle(node.online ? iosVerifyOSAccent(node.os, dark: isDark) : Color.secondary)
                .frame(width: 36)
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: node.node_id).font(.subheadline.weight(.medium)).lineLimit(2).truncationMode(.middle)
                Text(verbatim: appleVerifyOSName(node.os) + " · " + String.localizedStringWithFormat(
                    String(localized: "verify.slots"), node.busy_slots, node.max_slots
                )).font(.caption).foregroundStyle(.secondary)
            }
            Spacer(minLength: 4)
            Text(node.invoked ? String(localized: "verify.running") :
                    (node.online ? String(localized: "verify.online") : String(localized: "verify.offline")))
                .font(.caption.weight(.medium))
                .foregroundStyle(node.invoked ? DesignTokens.warningColor : (node.online ? DesignTokens.successColor : Color.secondary))
        }
        .padding(12)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        .accessibilityElement(children: .combine)
    }

    private func jobRow(_ job: AppleVerifyRunSummary.Job, showStatus: Bool) -> some View {
        let text = job.title
        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Label(job.heading(workerLabel), systemImage: iosVerifyOSIcon(job.target_os))
                    .font(.subheadline.weight(.medium)).lineLimit(2).truncationMode(.middle)
                Spacer()
                if showStatus {
                    Text(workerLabel(job.statusKey))
                        .font(job.waitingForCoordinator ? .subheadline.weight(.medium) : .caption)
                        .foregroundStyle(job.waitingForCoordinator ? Color.primary : Color.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if let detail = job.assignmentDetail(workerLabel) {
                Text(verbatim: detail).font(.footnote).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
            if job.waitingForCoordinator {
                Label(workerLabel("coordinatorHint"), systemImage: "bubble.left.and.bubble.right")
                    .font(.subheadline).foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text(verbatim: text)
                .font(job.command?.isEmpty == false ? .subheadline.monospaced() : .subheadline)
                .textSelection(.enabled)
            if let summary = job.summary, !summary.isEmpty {
                DisclosureGroup(workerLabel("results")) {
                    Text(verbatim: summary)
                        .font(.footnote).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 6)
                }
                .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                .font(.subheadline.weight(.medium))
            }
        }
    }

    private func runCard(_ entry: AppleVerifyRunSummary) -> some View {
        let run = entry.run
        let jobs = entry.currentJobs
        return VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline) {
                Text(workerLabel(entry.statusKey)).font(.subheadline.bold())
                Spacer()
                Text(String.localizedStringWithFormat(String(localized: "verify.epoch"), run.epoch))
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let snapshot = run.snapshotID {
                Text(String.localizedStringWithFormat(String(localized: "verify.snapshot"), String(snapshot.prefix(12))))
                    .font(.caption.monospaced()).foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
            let showStatus = entry.showsJobStatus
            ForEach(jobs) { job in jobRow(job, showStatus: showStatus) }
            if let branch = entry.verifiedBranch {
                Label(branch, systemImage: "arrow.triangle.branch").font(.caption.monospaced()).textSelection(.enabled)
            } else if run.requiresApproval {
                Text("verify.review_note").font(.subheadline).foregroundStyle(.primary)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 10) { decisionButtons(run) }.fixedSize(horizontal: true, vertical: false)
                    VStack(alignment: .leading, spacing: 8) { decisionButtons(run) }
                }
                .disabled(actionBusy || refreshingDecision || nodeFailed || runsFailed || actionFailed)
            } else if ["VERIFYING", "FIXING"].contains(run.phase) {
                Button(workerLabel("cancelRun"), role: .destructive) {
                    decision = AppleVerifyDecision(run: run, action: nil)
                }
                .buttonStyle(.bordered)
                .disabled(actionBusy || refreshingDecision || nodeFailed || runsFailed || actionFailed)
            }
        }
        .padding(14)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: DesignTokens.radius_lg, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.verify.run")
    }

    @ViewBuilder
    private func decisionButtons(_ run: AppleVerifyRunSummary.Run) -> some View {
        Button("verify.request_changes_btn") { decision = AppleVerifyDecision(run: run, action: .requestChanges) }.buttonStyle(.bordered)
        Button("verify.approve_btn") { decision = AppleVerifyDecision(run: run, action: .approve) }.buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 14))
    }

    private func poll(_ request: PollKey) async {
        guard request.active else { loading = false; return }
        var failures = 0
        while !Task.isCancelled {
            loading = true
            do {
                let updated = try await AppleVerifyHostAPI.fetchNodes(client)
                try Task.checkCancellation()
                if status != updated { status = updated }
                nodeFailed = false
                if request.expanded, !owner.isEmpty {
                    do {
                        let tasks = try await AppleVerifyHostAPI.fetchRuns(client, owner: owner)
                        try Task.checkCancellation()
                        if runs != tasks { runs = tasks }
                        runsFailed = false
                    } catch {
                        guard !Task.isCancelled else { return }
                        runsFailed = true
                    }
                }
            } catch {
                guard !Task.isCancelled else { return }
                nodeFailed = true
                runsFailed = request.expanded
            }
            loading = false
            if request.expanded { refreshingDecision = false }
            failures = nodeFailed || runsFailed ? min(failures + 1, 4) : 0
            let seconds = failures > 0 ? min(30, 2 << failures) :
                (request.replyRunning || status?.host.hasActivity == true ? 3 : (request.expanded ? 6 : 12))
            do { try await Task.sleep(for: .seconds(seconds)) } catch { return }
        }
    }

    private func decide(_ request: AppleVerifyDecision) {
        let run = request.run
        guard !actionBusy, !refreshingDecision, !actionFailed, !nodeFailed, !runsFailed,
              runs?.contains(where: { $0.run == run }) == true else { return }
        actionBusy = true
        Task {
            do {
                if let action = request.action {
                    try await AppleVerifyHostAPI.decide(client, owner: owner, run: run, action: action)
                } else {
                    try await AppleVerifyHostAPI.cancel(client, owner: owner, run: run)
                }
            } catch {
                actionFailed = true
            }
            refreshingDecision = true
            revision &+= 1
            actionBusy = false
        }
    }
}

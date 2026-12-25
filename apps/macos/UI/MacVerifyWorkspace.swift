// SPDX-License-Identifier: Apache-2.0
import AppKit
import SwiftUI

// Match Rust canonicalize(), including /private/var and /private/tmp.
// Foundation can shorten those paths again after resolving symlinks.
extension URL {
    nonisolated var macRepositoryPath: String {
        guard isFileURL, let canonical = realpath(path, nil) else { return standardizedFileURL.path }
        defer { free(canonical) }
        return String(cString: canonical)
    }
}

struct MacVerifyWorkspace: View {
    @Bindable var session: AppleVerifySession
    var chooseRepository: (() async -> URL?)?
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dismiss) private var dismiss
    @State private var pairing = false
    @State private var fileIssue: String?
    @State private var confirming: Decision?
    @State private var choosing = false

    private typealias Decision = AppleVerifyDecision

    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }
    private var busy: Bool { session.submitting || choosing }
    private var webURL: URL {
        session.client.baseURL.appendingPathComponent("workspace-review")
            .appending(queryItems: [URLQueryItem(name: "conversation", value: session.owner),
                                    URLQueryItem(name: "verify", value: "1")])
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let message = session.issue ?? fileIssue ?? (session.nodesFailed ? "unavailable" : session.runsFailed ? "runsUnavailable" : nil) {
                HStack {
                    Label(workerLabel(message), systemImage: "exclamationmark.triangle")
                        .foregroundStyle(MacDesignColor.danger)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button(workerLabel("refresh")) { reload() }.disabled(busy || session.refreshing)
                }
                .padding(.horizontal, 22).padding(.vertical, 10)
                .background(MacDesignColor.danger.opacity(0.07))
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if let task = session.confirmation {
                        review(task)
                    } else if session.showingHistory {
                        history
                    } else if let nodes = session.nodes {
                        if nodes.host.online_nodes > 0 { taskEditor }
                        else { offline(nodes) }
                    } else if !session.nodesFailed {
                        ProgressView().controlSize(.small).frame(maxWidth: .infinity).padding(.top, 50)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 22).padding(.vertical, 18)
                .disabled(busy)
            }
            .defaultScrollAnchor(centersEmptyState ? .center : .top, for: .alignment)
            .id(session.confirmation != nil ? 2 : (session.showingHistory ? 1 : 0))
            .transition(.opacity)
            .animation(reduceMotion ? nil : MacDesignTokens.Motion.reveal, value: session.showingHistory)
            Divider()
            footer
        }
        .frame(width: 608, height: min(630, max(416, (NSScreen.main?.visibleFrame.height ?? 760) - 130)))
        .background(MacDesignColor.panel)
        .interactiveDismissDisabled(busy)
        .sheet(isPresented: $pairing) {
            AppleWorkerPairingSheet(model: AppleWorkerPairing(client: session.client))
        }
        .sheet(item: $confirming) { decision in confirmDecision(decision) }
        .task(id: pairing || scenePhase == .background) {
            guard !pairing, scenePhase != .background else { return }
            while !Task.isCancelled {
                await session.refresh()
                let active = session.active || session.nodesFailed || session.runsFailed
                try? await Task.sleep(for: .seconds(active ? 3 : 15))
            }
        }
        .onChange(of: session.showingHistory) { _, _ in fileIssue = nil }
        .onChange(of: session.fileText) { _, _ in fileIssue = nil }
    }

    private var centersEmptyState: Bool {
        guard session.confirmation == nil else { return false }
        return session.showingHistory ? session.runs?.isEmpty != false : session.nodes?.nodes.isEmpty != false
    }

    private var header: some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                Text(workerLabel("title")).font(.title3.weight(.semibold))
                if let host = session.nodes?.host {
                    Text(workerLabel("onlineCount", ["count": String(host.online_nodes), "total": String(host.total_nodes)]))
                        .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                }
            }.frame(minHeight: 39)
            Spacer()
            if session.confirmation == nil {
                Picker(workerLabel("title"), selection: $session.showingHistory) {
                    Text(workerLabel("newTask")).tag(false)
                    Text(workerLabel("history")).tag(true)
                }
                .labelsHidden().pickerStyle(.segmented).fixedSize()
                .accessibilityIdentifier("worker.task.tabs")
                .disabled(busy)
            }
            Button { reload() } label: {
                Image(systemName: "arrow.clockwise").frame(width: 22, height: 22)
            }
            .buttonStyle(.borderless).help(workerLabel("refresh")).accessibilityLabel(workerLabel("refresh"))
            .disabled(busy || session.refreshing)
            if session.confirmation == nil {
                Button(workerLabel("done")) { dismiss() }.keyboardShortcut(.cancelAction).disabled(busy)
            }
        }
        .padding(.horizontal, 22).padding(.vertical, 14)
    }

    private func reload() {
        fileIssue = nil
        Task { await session.refresh(manual: true) }
    }

    private var pairButton: some View {
        Button { pairing = true } label: {
            Label(workerLabel("deviceSetup"), systemImage: "plus.rectangle.on.rectangle")
        }
        .accessibilityIdentifier("worker.pair.open")
    }

    @ViewBuilder
    private func offline(_ nodes: AppleVerifyNodesPayload) -> some View {
        VStack(spacing: 13) {
            Image(systemName: "desktopcomputer.and.macbook").font(.system(size: 36)).foregroundStyle(.secondary)
            Text(workerLabel("noNodes")).font(.headline).multilineTextAlignment(.center)
            Text(workerLabel("setupIntro")).multilineTextAlignment(.center).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            pairButton.buttonStyle(.nolaProminent).padding(.top, 3)
        }
        .padding(.vertical, 32).padding(.horizontal, 44)
        .frame(maxWidth: .infinity)
        if !nodes.nodes.isEmpty {
            Divider()
            ForEach(nodes.nodes) { node in
                HStack {
                    Label(node.id, systemImage: "desktopcomputer").lineLimit(2).truncationMode(.middle)
                    Spacer()
                    Text(appleVerifyOSName(node.os) + " · " + workerLabel("offline")).foregroundStyle(.secondary)
                }
            }
        }
    }

    private func repository(_ path: String) -> some View {
        Label {
            Text(verbatim: path).font(.callout).lineLimit(2).truncationMode(.middle)
                .textSelection(.enabled).help(path)
        } icon: {
            Image(systemName: "folder").foregroundStyle(.secondary)
        }
    }

    private func members(_ group: AppleVerifyDestination) -> some View {
        Text(verbatim: workerLabel.memberNames(group))
        .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder
    private var taskEditor: some View {
        HStack(spacing: 8) {
            if session.repository.isEmpty {
                Text(workerLabel("requireGit")).foregroundStyle(.secondary)
            } else { repository(session.repository) }
            Spacer()
            if let chooseRepository {
                Button(workerLabel("chooseProject")) {
                    choosing = true
                    Task {
                        defer { choosing = false }
                        if let selected = await chooseRepository() {
                            session.setRepository(selected.macRepositoryPath)
                        }
                    }
                }.fixedSize().accessibilityIdentifier("worker.task.project")
            }
        }

        VStack(alignment: .leading, spacing: 10) {
            Picker(workerLabel("taskKind"), selection: $session.forModel) {
                Text(workerLabel("modelCheck")).tag(true)
                Text(workerLabel("commandCheck")).tag(false)
            }
            .labelsHidden().pickerStyle(.segmented).controlSize(.large)
            .accessibilityIdentifier("worker.task.kind")
            .onChange(of: session.forModel) { _, _ in
                fileIssue = nil
                if session.target == nil { session.selection = nil }
            }
            Text(session.forModel ? workerLabel("modelNotice") : workerLabel("commandNotice"))
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(workerLabel("destination")).font(.headline)
                Spacer()
                pairButton.buttonStyle(.link)
            }
            if session.options.isEmpty {
                Text(workerLabel("noMatch")).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                VStack(alignment: .leading, spacing: 7) {
                    if session.options.count == 1, let target = session.target {
                        Label(workerLabel.destinationTitle(target), systemImage: "desktopcomputer").fontWeight(.medium)
                    } else {
                        Picker(workerLabel("targets"), selection: Binding(
                            get: { session.target?.id },
                            set: { session.selection = $0 }
                        )) {
                            Text(workerLabel("targets")).tag(AppleVerifyDestination.ID?.none)
                            ForEach(session.options) { group in
                                Text(verbatim: workerLabel.destinationTitle(group)).tag(Optional(group.id))
                            }
                        }.labelsHidden().accessibilityIdentifier("worker.task.target")
                    }
                    if let target = session.target { members(target) }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(12)
                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 10))
            }
        }
        if session.forModel {
            VStack(alignment: .leading, spacing: 8) {
                Text(workerLabel("goal")).font(.headline)
                TextField(workerLabel("enterGoal"), text: $session.goal, axis: .vertical)
                    .lineLimit(2...6).textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("worker.task.goal")
            }
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text(workerLabel("files")).font(.headline)
                    Spacer()
                    Button(workerLabel("chooseFiles")) { chooseFiles() }
                        .disabled(session.repository.isEmpty).accessibilityIdentifier("worker.task.files.choose")
                }
                TextField(workerLabel("paths"), text: $session.fileText, axis: .vertical)
                    .font(.body.monospaced()).lineLimit(2...6).textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("worker.task.files")
            }
        } else {
            VStack(alignment: .leading, spacing: 8) {
                Text(workerLabel("commandCheck")).font(.headline)
                TextField(workerLabel("commandPlaceholder"), text: $session.command, axis: .vertical)
                    .font(.body.monospaced()).lineLimit(2...6).textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("worker.task.command")
            }
        }
    }

    private func chooseFiles() {
        let root = URL(fileURLWithPath: session.repository, isDirectory: true)
        let panel = NSOpenPanel()
        panel.directoryURL = root
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        choosing = true
        panel.begin { response in
            defer { choosing = false }
            guard response == .OK else { return }
            var selected = session.files
            let prefix = root.path.hasSuffix("/") ? root.path : root.path + "/"
            for url in panel.urls {
                let path = url.macRepositoryPath
                guard path.hasPrefix(prefix), !path.contains(where: \.isNewline), !path.contains("\\"),
                      (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true else {
                    fileIssue = "invalidPaths"
                    return
                }
                let file = String(path.dropFirst(prefix.count))
                guard file == file.trimmingCharacters(in: .whitespacesAndNewlines) else {
                    fileIssue = "invalidPaths"
                    return
                }
                if !selected.contains(file) { selected.append(file) }
            }
            fileIssue = AppleReadOnlyTask.fileIssue(selected)
            if fileIssue == nil { session.fileText = selected.joined(separator: "\n") }
        }
    }

    @ViewBuilder
    private func review(_ task: AppleReadOnlyTask) -> some View {
        Text(workerLabel("checkDispatch")).font(.title2.weight(.semibold))
        repository(task.repository)
        Divider()
        VStack(alignment: .leading, spacing: 6) {
            Text(workerLabel("destination")).font(.headline)
            Text(verbatim: workerLabel.destinationTitle(task.destination))
            members(task.destination)
        }
        Divider()
        VStack(alignment: .leading, spacing: 8) {
            switch task.work {
            case let .review(goal, files):
                Text(workerLabel("modelCheck")).font(.headline)
                Text(verbatim: goal).textSelection(.enabled)
                Text(workerLabel("files")).font(.headline).padding(.top, 6)
                Text(verbatim: files.joined(separator: "\n")).font(.callout.monospaced()).textSelection(.enabled)
            case let .command(command):
                Text(workerLabel("commandCheck")).font(.headline)
                Text(verbatim: command).font(.body.monospaced()).textSelection(.enabled)
            }
        }
        VStack(alignment: .leading, spacing: 7) {
            Label(workerLabel("snapshotNotice"), systemImage: "shippingbox")
            Label(task.work.isModel ? workerLabel("modelNotice") : workerLabel("commandNotice"),
                  systemImage: task.work.isModel ? "sparkles" : "terminal")
        }
        .fixedSize(horizontal: false, vertical: true).font(.callout)
        .frame(maxWidth: .infinity, alignment: .leading).padding(14)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 10))
    }

    @ViewBuilder
    private var history: some View {
        if let entries = session.runs {
            if entries.isEmpty {
                VStack(spacing: 14) {
                    Image(systemName: "tray").font(.title).foregroundStyle(.secondary)
                    Text(workerLabel("noRuns")).font(.headline)
                    Button(workerLabel("newTask")) { session.showingHistory = false }
                }.frame(maxWidth: .infinity)
            } else {
                LazyVStack(alignment: .leading, spacing: 12) {
                    ForEach(entries) { entry in
                        runCard(entry, expanded: (session.selectedRun ?? entries.first?.id) == entry.id)
                    }
                }
            }
        } else if !session.runsFailed {
            ProgressView().controlSize(.small).frame(maxWidth: .infinity)
        }
    }

    private func runCard(_ entry: AppleVerifyRunSummary, expanded: Bool) -> some View {
        let run = entry.run
        let jobs = entry.currentJobs
        return DisclosureGroup(isExpanded: Binding(
            get: { expanded },
            set: { session.selectedRun = $0 ? entry.id : "" }
        )) {
            VStack(alignment: .leading, spacing: 12) {
                if let root = run.sandbox_path ?? run.repo_root { repository(root) }
                ForEach(jobs) { job in
                    Divider()
                    HStack(alignment: .firstTextBaseline) {
                        Label([appleVerifyOSName(job.target_os), job.claimed_by_node_id].compactMap { $0 }
                            .joined(separator: " · "), systemImage: "desktopcomputer")
                            .lineLimit(2).truncationMode(.middle)
                        Spacer()
                        Text(workerLabel(job.statusKey)).foregroundStyle(.secondary)
                    }
                    Text(verbatim: job.title).font(job.command == nil ? .body : .body.monospaced()).textSelection(.enabled)
                    if let files = job.touch_paths, !files.isEmpty {
                        Text(verbatim: files.joined(separator: "\n")).font(.callout.monospaced())
                            .foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    if let summary = job.summary, !summary.isEmpty {
                        Text(workerLabel("results")).font(.headline)
                        Text(verbatim: summary).textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                if let branch = entry.verifiedBranch {
                    Label(branch, systemImage: "checkmark.circle")
                        .font(.callout.monospaced()).textSelection(.enabled)
                } else if run.phase == "AWAITING_APPROVAL" {
                    Divider()
                    Text(workerLabel("reviewNote")).foregroundStyle(.secondary)
                    HStack {
                        Button(workerLabel("requestChangesBtn")) { confirming = Decision(run: run, action: .requestChanges) }
                        Spacer()
                        Button(workerLabel("approveBtn")) { confirming = Decision(run: run, action: .approve) }
                            .buttonStyle(.nolaProminent)
                    }.disabled(session.shouldReload || session.runsFailed)
                } else if ["VERIFYING", "FIXING"].contains(run.phase) {
                    Button(workerLabel("cancelRun"), role: .destructive) { confirming = Decision(run: run, action: nil) }
                        .disabled(session.shouldReload || session.runsFailed)
                }
            }.padding(.top, 12)
        } label: {
            VStack(alignment: .leading, spacing: 5) {
                HStack {
                    Text(workerLabel(entry.statusKey)).font(.headline)
                    Spacer()
                    Text(workerLabel("epoch", ["epoch": String(run.epoch)]) + " · " + String(run.snapshot_oid.prefix(10)))
                        .font(.callout.monospaced()).foregroundStyle(.secondary)
                }
                if !expanded, let title = jobs.first?.title {
                    Text(verbatim: title).lineLimit(1).foregroundStyle(.secondary)
                }
            }.contentShape(Rectangle())
        }
        .padding(14)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 12))
        .accessibilityIdentifier("worker.task.run.\(entry.id)")
    }

    private func confirmDecision(_ decision: Decision) -> some View {
        let action = decision.action
        let run = decision.run
        let title = workerLabel(decision.titleKey)
        return VStack(alignment: .leading, spacing: 14) {
            Text(title).font(.title3.bold())
            if let root = run.sandbox_path ?? run.repo_root { repository(root) }
            Text(workerLabel("snapshot", ["oid": run.snapshot_oid])).font(.callout.monospaced())
                .textSelection(.enabled)
            Text(workerLabel(decision.detailKey))
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                Button(workerLabel("workerCancel")) { confirming = nil }.keyboardShortcut(.cancelAction)
                Spacer()
                Button(action == nil ? workerLabel("cancelRun") : title) {
                    confirming = nil
                    Task {
                        if let action { await session.decide(run, action) }
                        else { await session.cancel(run) }
                    }
                }
                .disabled(session.runsFailed || session.shouldReload || session.runs?.contains(where: { $0.run == run }) != true)
            }
        }.padding(22).frame(width: 460)
    }

    private var footer: some View {
        HStack(spacing: 12) {
            if session.confirmation != nil {
                if session.submitting {
                    ProgressView().controlSize(.small)
                    Text(workerLabel("startingRun")).foregroundStyle(.secondary)
                } else {
                    Button(workerLabel("backToEdit")) { session.edit() }.keyboardShortcut(.cancelAction)
                }
                Spacer()
                Button(workerLabel("sendTask")) { Task { await session.send() } }
                    .buttonStyle(.nolaProminent).accessibilityIdentifier("worker.task.send")
                    .disabled(busy || session.nodesFailed || session.runsFailed || session.shouldReload)
            } else {
                Link(destination: webURL) {
                    Label(workerLabel("advanced"), systemImage: "arrow.up.right.square")
                }
                Spacer()
                if !session.showingHistory && (session.nodes?.host.online_nodes ?? 0) > 0 {
                    if let issue = session.missing, !["noMatch", "requireGit", "unavailable"].contains(issue) {
                        Text(workerLabel(issue)).foregroundStyle(.secondary).font(.caption)
                            .multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true)
                    }
                    Button(workerLabel("checkDispatch")) { session.review() }
                        .buttonStyle(.nolaProminent).accessibilityIdentifier("worker.task.review")
                        .disabled(session.missing != nil || busy || session.shouldReload)
                } else if session.submitting {
                    ProgressView().controlSize(.small)
                }
            }
        }
        .frame(minHeight: 30)
        .padding(.horizontal, 22).padding(.vertical, 14)
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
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
    var chooseRepository: (() async -> URL?)? = nil
    var isWorkspaceTab: Bool = false
    var embeddedInScrollPage: Bool = false
    var onOpenPairingTab: (() -> Void)? = nil
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dismiss) private var dismiss
    @State private var pairing = false
    @State private var fileIssue: String?
    @State private var confirming: Decision?
    @State private var choosing = false

    private typealias Decision = AppleVerifyDecision

    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }
    private var busy: Bool { session.submitting || choosing }
    private var hasFooter: Bool {
        session.confirmation != nil || session.submitting
            || (!session.showingHistory && (session.nodes?.host.online_nodes ?? 0) > 0)
    }

    // Unified main-conversation typography scale (15.5pt proseBody, 15pt controls, 14pt monospace, 16-20pt headings).
    private var titleFont: Font { isWorkspaceTab ? .system(size: 20, weight: .semibold) : .title3.weight(.semibold) }
    private var headingFont: Font { isWorkspaceTab ? .system(size: 16.5, weight: .semibold) : .headline }
    private var bodyFont: Font { isWorkspaceTab ? .system(size: 15.5) : .callout }
    private var controlFont: Font { isWorkspaceTab ? .system(size: 15) : .callout }
    private var codeFont: Font { isWorkspaceTab ? .system(size: 14, design: .monospaced) : .body.monospaced() }
    private var metaFont: Font { isWorkspaceTab ? .system(size: 13.5) : .caption }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let message = session.issue ?? fileIssue ?? (session.nodesFailed ? "unavailable" : session.runsFailed ? "runsUnavailable" : nil) {
                HStack(spacing: 12) {
                    Label(workerLabel(message), systemImage: "exclamationmark.triangle")
                        .font(bodyFont)
                        .foregroundStyle(MacDesignColor.danger)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button(workerLabel("refresh")) { reload() }.disabled(busy || session.refreshing)
                }
                .padding(.horizontal, isWorkspaceTab ? 28 : 22)
                .padding(.vertical, 12)
                .background(MacDesignColor.danger.opacity(0.08))
            }
            if embeddedInScrollPage {
                VStack(alignment: .leading, spacing: 20) {
                    if let task = session.confirmation {
                        review(task)
                    } else if session.showingHistory {
                        history
                    } else if let nodes = session.nodes {
                        if nodes.host.online_nodes > 0 { taskEditor }
                        else { offline(nodes) }
                    } else if !session.nodesFailed {
                        ProgressView().controlSize(.regular).frame(maxWidth: .infinity).padding(.vertical, 36)
                    }
                }
                .padding(.vertical, 16)
                .disabled(busy)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: isWorkspaceTab ? 22 : 18) {
                        if let task = session.confirmation {
                            review(task)
                        } else if session.showingHistory {
                            history
                        } else if let nodes = session.nodes {
                            if nodes.host.online_nodes > 0 { taskEditor }
                            else { offline(nodes) }
                        } else if !session.nodesFailed {
                            ProgressView().controlSize(.regular).frame(maxWidth: .infinity).padding(.top, 56)
                        }
                    }
                    .frame(maxWidth: isWorkspaceTab ? 1040 : .infinity, alignment: .leading)
                    .padding(.horizontal, isWorkspaceTab ? 28 : 22)
                    .padding(.vertical, isWorkspaceTab ? 24 : 18)
                    .frame(maxWidth: .infinity, alignment: .center)
                    .disabled(busy)
                }
                .defaultScrollAnchor(centersEmptyState ? .center : .top, for: .alignment)
                .id(session.confirmation != nil ? 2 : (session.showingHistory ? 1 : 0))
                .transition(.opacity)
                .animation(MacDesignTokens.Motion.reveal, value: session.showingHistory)
            }
            if hasFooter {
                Divider()
                footer
            }
        }
        .modifier(MacVerifyFrameModifier(isWorkspaceTab: isWorkspaceTab, embedded: embeddedInScrollPage))
        .background(embeddedInScrollPage ? Color.clear : (isWorkspaceTab ? MacDesignColor.canvas : MacDesignColor.panel))
        .interactiveDismissDisabled(!isWorkspaceTab && busy)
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
        .onCoreChange([.devices]) { Task { await session.refresh() } }
        .onChange(of: session.showingHistory) { _, _ in fileIssue = nil }
        .onChange(of: session.fileText) { _, _ in fileIssue = nil }
    }

    private var centersEmptyState: Bool {
        guard session.confirmation == nil else { return false }
        return session.showingHistory ? session.runs?.isEmpty != false : session.nodes?.nodes.isEmpty != false
    }

    private var header: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(workerLabel("title")).font(titleFont)
                if let host = session.nodes?.host {
                    Text(workerLabel("onlineCount", ["count": String(host.online_nodes), "total": String(host.total_nodes)]))
                        .font(metaFont).foregroundStyle(.secondary).monospacedDigit()
                }
            }.frame(minHeight: 40)
            Spacer()
            if session.confirmation == nil {
                Picker(workerLabel("title"), selection: $session.showingHistory) {
                    Text(workerLabel("newTask")).tag(false)
                    Text(workerLabel("history")).tag(true)
                }
                .labelsHidden().pickerStyle(.segmented).controlSize(isWorkspaceTab ? .large : .regular).fixedSize()
                .accessibilityIdentifier("worker.task.tabs")
                .disabled(busy)
            }
            if isWorkspaceTab {
                pairButton.buttonStyle(MacActionButtonStyle())
            }
            Button { reload() } label: {
                Image(systemName: "arrow.clockwise").frame(width: 22, height: 22)
            }
            .buttonStyle(.borderless).help(workerLabel("refresh")).accessibilityLabel(workerLabel("refresh"))
            .disabled(busy || session.refreshing)
            if !isWorkspaceTab && session.confirmation == nil {
                Button(workerLabel("done")) { dismiss() }.keyboardShortcut(.cancelAction).disabled(busy)
            }
        }
        .frame(maxWidth: embeddedInScrollPage ? .infinity : (isWorkspaceTab ? 1040 : .infinity))
        .padding(.horizontal, embeddedInScrollPage ? 0 : (isWorkspaceTab ? 28 : 22))
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .center)
    }

    private func reload() {
        fileIssue = nil
        Task { await session.refresh(manual: true) }
    }

    private var pairButton: some View {
        Button {
            if let onOpenPairingTab {
                onOpenPairingTab()
            } else {
                pairing = true
            }
        } label: {
            Label(workerLabel("deviceSetup"), systemImage: "plus.rectangle.on.rectangle")
                .font(.system(size: isWorkspaceTab ? 14.5 : 13.5, weight: .medium))
        }
        .accessibilityIdentifier("worker.pair.open")
    }

    @ViewBuilder
    private func offline(_ nodes: AppleVerifyNodesPayload) -> some View {
        VStack(spacing: 14) {
            Image(systemName: "desktopcomputer.and.macbook").font(.system(size: 40)).foregroundStyle(.secondary)
            Text(workerLabel("noNodes")).font(headingFont).multilineTextAlignment(.center)
            Text(workerLabel("setupIntro")).font(bodyFont).multilineTextAlignment(.center).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: 620)
            pairButton.buttonStyle(.nolaProminent).controlSize(.large).padding(.top, 4)
        }
        .padding(.vertical, 36).padding(.horizontal, 36)
        .frame(maxWidth: .infinity)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        if !nodes.nodes.isEmpty {
            Divider()
            ForEach(nodes.nodes) { node in
                HStack {
                    Label(node.id, systemImage: "desktopcomputer").font(controlFont).lineLimit(2).truncationMode(.middle)
                    Spacer()
                    Text(appleVerifyOSName(node.os) + " · " + workerLabel("offline")).font(metaFont).foregroundStyle(.secondary)
                }
                .padding(.vertical, 4)
            }
        }
    }

    private func repository(_ path: String) -> some View {
        Label {
            Text(verbatim: path).font(codeFont).lineLimit(2).truncationMode(.middle)
                .textSelection(.enabled).help(path)
        } icon: {
            Image(systemName: "folder").foregroundStyle(.secondary)
        }
    }

    private func members(_ group: AppleVerifyDestination) -> some View {
        Text(verbatim: workerLabel.memberNames(group))
        .font(bodyFont).foregroundStyle(.secondary).textSelection(.enabled)
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder
    private var taskEditor: some View {
        HStack(spacing: 10) {
            if session.repository.isEmpty {
                Text(workerLabel("requireGit")).font(bodyFont).foregroundStyle(.secondary)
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
                }.fixedSize().controlSize(isWorkspaceTab ? .large : .regular).accessibilityIdentifier("worker.task.project")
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
                .font(bodyFont).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(workerLabel("destination")).font(headingFont)
                Spacer()
                pairButton.buttonStyle(.link)
            }
            if session.options.isEmpty {
                Text(workerLabel("noMatch")).font(bodyFont).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    if session.options.count == 1, let target = session.target {
                        Label(workerLabel.destinationTitle(target), systemImage: "desktopcomputer").font(controlFont.weight(.medium))
                    } else {
                        Picker(workerLabel("targets"), selection: Binding(
                            get: { session.target?.id },
                            set: { session.selection = $0 }
                        )) {
                            Text(workerLabel("targets")).tag(AppleVerifyDestination.ID?.none)
                            ForEach(session.options) { group in
                                Text(verbatim: workerLabel.destinationTitle(group)).tag(Optional(group.id))
                            }
                        }.labelsHidden().controlSize(isWorkspaceTab ? .large : .regular).accessibilityIdentifier("worker.task.target")
                    }
                    if let target = session.target { members(target) }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(14)
                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 12))
            }
        }
        if session.forModel {
            VStack(alignment: .leading, spacing: 8) {
                Text(workerLabel("goal")).font(headingFont)
                TextField(workerLabel("enterGoal"), text: $session.goal, axis: .vertical)
                    .font(bodyFont)
                    .lineLimit(3...8).textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("worker.task.goal")
            }
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text(workerLabel("files")).font(headingFont)
                    Spacer()
                    Button(workerLabel("chooseFiles")) { chooseFiles() }
                        .disabled(session.repository.isEmpty).accessibilityIdentifier("worker.task.files.choose")
                }
                TextField(workerLabel("paths"), text: $session.fileText, axis: .vertical)
                    .font(codeFont).lineLimit(3...8).textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("worker.task.files")
            }
        } else {
            VStack(alignment: .leading, spacing: 8) {
                Text(workerLabel("commandCheck")).font(headingFont)
                TextField(workerLabel("commandPlaceholder"), text: $session.command, axis: .vertical)
                    .font(codeFont).lineLimit(3...8).textFieldStyle(.roundedBorder)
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
        Text(workerLabel("checkDispatch")).font(.system(size: isWorkspaceTab ? 22 : 20, weight: .semibold))
        repository(task.repository)
        Divider()
        VStack(alignment: .leading, spacing: 6) {
            Text(workerLabel("destination")).font(headingFont)
            Text(verbatim: workerLabel.destinationTitle(task.destination)).font(bodyFont)
            members(task.destination)
        }
        Divider()
        VStack(alignment: .leading, spacing: 8) {
            switch task.work {
            case let .review(goal, files):
                Text(workerLabel("modelCheck")).font(headingFont)
                Text(verbatim: goal).font(bodyFont).textSelection(.enabled)
                Text(workerLabel("files")).font(headingFont).padding(.top, 6)
                Text(verbatim: files.joined(separator: "\n")).font(codeFont).textSelection(.enabled)
            case let .command(command):
                Text(workerLabel("commandCheck")).font(headingFont)
                Text(verbatim: command).font(codeFont).textSelection(.enabled)
            }
        }
        VStack(alignment: .leading, spacing: 8) {
            Label(workerLabel("snapshotNotice"), systemImage: "shippingbox")
            Label(task.work.isModel ? workerLabel("modelNotice") : workerLabel("commandNotice"),
                  systemImage: task.work.isModel ? "sparkles" : "terminal")
        }
        .fixedSize(horizontal: false, vertical: true).font(bodyFont)
        .frame(maxWidth: .infinity, alignment: .leading).padding(16)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 12))
    }

    @ViewBuilder
    private var history: some View {
        if let entries = session.runs {
            if entries.isEmpty {
                VStack(spacing: 14) {
                    Image(systemName: "tray").font(.title).foregroundStyle(.secondary)
                    Text(workerLabel("noRuns")).font(headingFont)
                    Button(workerLabel("newTask")) { session.showingHistory = false }
                        .controlSize(isWorkspaceTab ? .large : .regular)
                }.frame(maxWidth: .infinity).padding(.vertical, 36)
            } else {
                LazyVStack(alignment: .leading, spacing: 14) {
                    ForEach(entries) { entry in
                        runCard(entry, expanded: (session.selectedRun ?? entries.first?.id) == entry.id)
                    }
                }
            }
        } else if !session.runsFailed {
            ProgressView().controlSize(.regular).frame(maxWidth: .infinity)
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
                let showStatus = entry.showsJobStatus
                ForEach(jobs) { job in
                    Divider()
                    HStack(alignment: .firstTextBaseline) {
                        Label(job.heading(workerLabel), systemImage: "desktopcomputer")
                            .font(controlFont.weight(.medium))
                            .lineLimit(2).truncationMode(.middle)
                        Spacer()
                        if showStatus {
                            Text(workerLabel(job.statusKey))
                                .font(job.waitingForCoordinator ? .subheadline.weight(.medium) : metaFont)
                                .foregroundStyle(job.waitingForCoordinator ? Color.primary : Color.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    if let detail = job.assignmentDetail(workerLabel) {
                        Text(verbatim: detail).font(metaFont).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                    if job.waitingForCoordinator {
                        Label(workerLabel("coordinatorHint"), systemImage: "bubble.left.and.bubble.right")
                            .font(.subheadline).foregroundStyle(.primary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Text(verbatim: job.title).font(job.command == nil ? bodyFont : codeFont).textSelection(.enabled)
                    if let files = job.touch_paths, !files.isEmpty {
                        Text(verbatim: files.joined(separator: "\n")).font(codeFont)
                            .foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    if let summary = job.summary, !summary.isEmpty {
                        Text(workerLabel("results")).font(headingFont)
                        Text(verbatim: summary).font(bodyFont).textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                if let branch = entry.verifiedBranch {
                    Label(branch, systemImage: "checkmark.circle")
                        .font(codeFont).textSelection(.enabled)
                } else if run.requiresApproval {
                    Divider()
                    Text(workerLabel("reviewNote")).font(bodyFont).foregroundStyle(.secondary)
                    HStack {
                        Button(workerLabel("requestChangesBtn")) { confirming = Decision(run: run, action: .requestChanges) }
                            .controlSize(isWorkspaceTab ? .large : .regular)
                        Spacer()
                        Button(workerLabel("approveBtn")) { confirming = Decision(run: run, action: .approve) }
                            .buttonStyle(.nolaProminent)
                            .controlSize(isWorkspaceTab ? .large : .regular)
                    }.disabled(session.shouldReload || session.runsFailed)
                } else if ["VERIFYING", "FIXING"].contains(run.phase) {
                    Button(workerLabel("cancelRun"), role: .destructive) { confirming = Decision(run: run, action: nil) }
                        .disabled(session.shouldReload || session.runsFailed)
                }
            }.padding(.top, 12)
        } label: {
            VStack(alignment: .leading, spacing: 5) {
                HStack {
                    Text(workerLabel(entry.statusKey)).font(headingFont)
                    Spacer()
                    let epoch = workerLabel("epoch", ["epoch": String(run.epoch)])
                    Text(epoch + (run.snapshotID.map { " · " + String($0.prefix(10)) } ?? ""))
                        .font(codeFont).foregroundStyle(.secondary)
                }
                if !expanded, let first = jobs.first {
                    let preview = [first.assignment?.displayName, first.title].compactMap { $0 }.joined(separator: " · ")
                    Text(verbatim: preview).font(bodyFont).lineLimit(1).foregroundStyle(.secondary)
                }
            }
        }
        .disclosureGroupStyle(MacRowDisclosureStyle())
        .padding(16)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 14))
        .accessibilityIdentifier("worker.task.run.\(entry.id)")
    }

    private func confirmDecision(_ decision: Decision) -> some View {
        let action = decision.action
        let run = decision.run
        let title = workerLabel(decision.titleKey)
        return VStack(alignment: .leading, spacing: 14) {
            Text(title).font(.title3.bold())
            if let root = run.sandbox_path ?? run.repo_root { repository(root) }
            if let snapshot = run.snapshotID {
                Text(workerLabel("snapshot", ["oid": snapshot])).font(codeFont)
                    .textSelection(.enabled)
            }
            Text(workerLabel(decision.detailKey))
                .font(bodyFont)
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
        }.padding(22).frame(width: 480)
    }

    private var footer: some View {
        HStack(spacing: 12) {
            if session.confirmation != nil {
                if session.submitting {
                    ProgressView().controlSize(.small)
                    Text(workerLabel("startingRun")).font(bodyFont).foregroundStyle(.secondary)
                } else {
                    Button(workerLabel("backToEdit")) { session.edit() }
                        .controlSize(isWorkspaceTab ? .large : .regular)
                        .keyboardShortcut(.cancelAction)
                }
                Spacer()
                Button(workerLabel("sendTask")) { Task { await session.send() } }
                    .buttonStyle(.nolaProminent)
                    .controlSize(isWorkspaceTab ? .large : .regular)
                    .accessibilityIdentifier("worker.task.send")
                    .disabled(busy || session.nodesFailed || session.runsFailed || session.shouldReload)
            } else {
                Spacer()
                if !session.showingHistory && (session.nodes?.host.online_nodes ?? 0) > 0 {
                    if let issue = session.missing, !["noMatch", "requireGit", "unavailable"].contains(issue) {
                        Text(workerLabel(issue)).foregroundStyle(.secondary).font(metaFont)
                            .multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true)
                    }
                    Button(workerLabel("checkDispatch")) { session.review() }
                        .buttonStyle(.nolaProminent)
                        .controlSize(isWorkspaceTab ? .large : .regular)
                        .accessibilityIdentifier("worker.task.review")
                        .disabled(session.missing != nil || busy || session.shouldReload)
                } else if session.submitting {
                    ProgressView().controlSize(.small)
                }
            }
        }
        .frame(maxWidth: embeddedInScrollPage ? .infinity : (isWorkspaceTab ? 1040 : .infinity))
        .frame(minHeight: 34)
        .padding(.horizontal, embeddedInScrollPage ? 0 : (isWorkspaceTab ? 28 : 22))
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .center)
    }
}

private struct MacVerifyFrameModifier: ViewModifier {
    let isWorkspaceTab: Bool
    var embedded: Bool = false

    func body(content: Content) -> some View {
        if embedded {
            content.frame(maxWidth: .infinity, alignment: .leading)
        } else if isWorkspaceTab {
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            content.frame(width: 608, height: min(630, max(416, (NSScreen.main?.visibleFrame.height ?? 760) - 130)))
        }
    }
}

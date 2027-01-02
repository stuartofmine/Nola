// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// Conversation, action, task or run, and what to do next.
typealias IOSDispatchControl = @MainActor (String, String, String, String?) async throws -> AgentCoreJSONValue

private func dispatchText(_ key: String, _ fallback: String) -> String {
    NSLocalizedString(key, tableName: "ConversationInspector", value: fallback, comment: "Work handed to other agents")
}

private func dispatchTone(_ tone: String) -> Color {
    switch tone {
    case "active": DesignTokens.infoColor
    case "waiting", "attention": DesignTokens.warningColor
    case "success": DesignTokens.successColor
    case "danger": DesignTokens.dangerColor
    default: DesignTokens.secondaryContentColor
    }
}

@MainActor
@Observable
final class IOSDispatchModel {
    nonisolated struct Report: Decodable, Sendable {
        let diff_patch, git_status: String
        let verify_output: String?
        let files: [AppleChangedFile]?
    }

    struct Changes: Identifiable {
        let id, title: String
        let report: Report
    }

    private(set) var busyID: String?
    private(set) var failure: (id: String, text: String)?
    var continuingID: String?
    var instruction = ""
    var changes: Changes?
    var confirming: AppleCoreAction?
    fileprivate var confirm: @MainActor () -> Void = {}

    func perform(_ action: String, id: String, title: String = "", prompt: String? = nil,
                 control: @MainActor (String, String, String?) async throws -> AgentCoreJSONValue,
                 changed: @MainActor () -> Void) async {
        guard busyID == nil else { return }
        (busyID, failure) = (id, nil)
        defer { busyID = nil }
        do {
            let answer = try await control(action, id, prompt)
            if action == "diff" {
                let report = try AppleJSONCodec.decoder.decode(Report.self, from: AppleJSONCodec.encoder.encode(answer))
                changes = Changes(id: id, title: title, report: report)
            } else {
                if action == "continue" { (continuingID, instruction) = (nil, "") }
                NolaHaptics.success()
                changed()
            }
        } catch is CancellationError {
        } catch { failure = (id, error.localizedDescription) }
    }
}

extension View {
    /// The questions and the changes of dispatched work. They belong to the whole list, not to a row that can scroll away.
    func presentsDispatch(_ model: IOSDispatchModel) -> some View {
        @Bindable var model = model
        return confirmsCoreAction($model.confirming) { _ in model.confirm() }
            .sheet(item: $model.changes) {
                IOSDispatchChanges(title: $0.title, report: $0.report)
            }
    }
}

/// Work handed to other agents. Core writes every text and decides which actions fit.
struct IOSDispatchedWork: View {
    let tasks: [AppleInspectorTaskList.Item]
    let model: IOSDispatchModel
    /// Action, task or run, and what to do next.
    let control: @MainActor (String, String, String?) async throws -> AgentCoreJSONValue
    let changed: @MainActor () -> Void

    private struct Run: Identifiable {
        let id: String
        var tasks: [AppleInspectorTaskList.Item]
    }

    private var runs: [Run] {
        tasks.reduce(into: []) { runs, task in
            let id = task.lineage?.parent_task_id ?? ""
            if let at = runs.firstIndex(where: { $0.id == id }) { runs[at].tasks.append(task) } else { runs.append(Run(id: id, tasks: [task])) }
        }
    }

    var body: some View {
        ForEach(runs) { run in
            Section(dispatchText("dispatch.title", "Delegated work")) {
                if let head = run.tasks.lazy.compactMap({ $0.view?.run }).first { header(head, id: run.id) }
                ForEach(run.tasks) { task in
                    if let view = task.view { row(task, view) }
                }
            }
        }
    }

    private func perform(_ action: String, _ id: String, prompt: String? = nil) {
        let title = tasks.first { $0.id == id }?.title ?? ""
        Task {
            await model.perform(action, id: id, title: title, prompt: prompt, control: control, changed: changed)
        }
    }

    private func choose(_ action: AppleCoreAction, _ id: String) {
        if action.confirm != nil {
            model.confirm = { perform(action.id, id) }
            model.confirming = action
        } else if action.id == "continue" {
            withAnimation(DesignTokens.disclosureAnimation) { (model.continuingID, model.instruction) = (model.continuingID == id ? nil : id, "") }
        } else { perform(action.id, id) }
    }

    private func header(_ run: AppleDispatchedTask.Run, id: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                Text(verbatim: run.title).font(.subheadline.weight(.semibold)).lineLimit(2)
                Spacer(minLength: 4)
                Text(verbatim: [run.status, run.count].compactMap { $0 }.joined(separator: " "))
                    .font(.caption.weight(.semibold)).monospacedDigit().foregroundStyle(dispatchTone(run.tone))
                    .padding(.horizontal, 8).padding(.vertical, 3).background(dispatchTone(run.tone).opacity(0.12), in: Capsule())
                ForEach(run.actions) { action in
                    Button(action.label) { choose(action, id) }.buttonStyle(NolaSecondaryButtonStyle()).controlSize(.small).disabled(model.busyID != nil)
                }
            }
            failureText(id)
        }
        .accessibilityIdentifier("inspector.dispatch.\(id)")
    }

    private func row(_ task: AppleInspectorTaskList.Item, _ view: AppleDispatchedTask) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Circle().fill(dispatchTone(view.tone)).frame(width: 7, height: 7).padding(.top, 7).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: task.title ?? "").font(.body).lineLimit(2)
                    Spacer(minLength: 4)
                    Text(verbatim: view.status).font(.footnote.weight(.medium)).foregroundStyle(dispatchTone(view.tone))
                }
                facts(view)
                if let notice = view.notice {
                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                        Text(verbatim: notice.text).lineLimit(4)
                        if let at = notice.at_ms { Text(Date(timeIntervalSince1970: Double(at) / 1000), style: .time).monospacedDigit() }
                    }
                    .font(.footnote).foregroundStyle(dispatchTone(notice.tone))
                } else if view.tone != "active", let summary = task.current_step, !summary.isEmpty {
                    Text(verbatim: summary).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(4)
                }
                if !view.actions.isEmpty {
                    AppleBadgeFlowLayout(spacing: 8) {
                        ForEach(view.actions) { action in
                            if action.id == "merge" {
                                Button(action.label) { choose(action, task.id) }.buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 14))
                            } else {
                                Button(action.label) { choose(action, task.id) }.buttonStyle(NolaSecondaryButtonStyle())
                            }
                        }
                    }
                    .font(.subheadline.weight(.medium)).controlSize(.small).disabled(model.busyID != nil).padding(.top, 4)
                }
                failureText(task.id)
                if model.continuingID == task.id, let action = view.actions.first(where: { $0.id == "continue" }) { continueField(task.id, label: action.label) }
            }
        }
        .padding(.vertical, 4)
        .accessibilityIdentifier("inspector.dispatch.task.\(task.id)")
    }

    private func facts(_ view: AppleDispatchedTask) -> some View {
        HStack(spacing: 5) {
            Text(verbatim: [view.agent, view.progress ?? "", view.files ?? ""].filter { !$0.isEmpty }.joined(separator: " · ")).lineLimit(1)
            if view.files != nil {
                if view.insertions > 0 { Text(verbatim: "+\(view.insertions)").foregroundStyle(DesignTokens.successColor) }
                if view.deletions > 0 { Text(verbatim: "−\(view.deletions)").foregroundStyle(DesignTokens.dangerColor) }
            }
        }
        .font(.caption).monospacedDigit().foregroundStyle(DesignTokens.secondaryContentColor)
    }

    private func continueField(_ id: String, label: String) -> some View {
        @Bindable var model = model
        let text = model.instruction.trimmingCharacters(in: .whitespacesAndNewlines)
        return HStack(alignment: .bottom, spacing: 8) {
            TextField(dispatchText("dispatch.continue_hint", "What should happen next?"), text: $model.instruction, axis: .vertical)
                .lineLimit(1...5).nolaInputFieldSurface()
            Button { perform("continue", id, prompt: text) } label: {
                Image(systemName: "arrow.up.circle.fill")
                    .font(.title2)
                    .foregroundStyle((text.isEmpty || model.busyID != nil) ? DesignTokens.secondaryContentColor.opacity(0.45) : Color.accentColor)
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain).disabled(text.isEmpty || model.busyID != nil).accessibilityLabel(label)
        }
        .padding(.top, 4)
    }

    @ViewBuilder private func failureText(_ id: String) -> some View {
        if let failure = model.failure, failure.id == id {
            Text(verbatim: failure.text).font(.footnote).foregroundStyle(DesignTokens.dangerColor).fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// The conversation of a task, as the action "open" of Core names it.
struct IOSTaskConversation: Hashable, Identifiable {
    let parent, child, task: String
    var id: String { child }
}

/// A task that the agent handed out itself. It reads like work handed to other agents.
struct IOSDelegatedTask: View {
    let task: AppleInspectorTaskList.Item
    let model: IOSDispatchModel
    let choose: @MainActor (AppleCoreAction) -> Void
    @Environment(\.locale) private var locale

    private var title: String {
        for candidate in [task.displayTitle(locale: locale), task.lineage?.title, task.current_step] {
            if let text = candidate?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty { return text }
        }
        return NSLocalizedString("chat.task.agent", value: "Background agent", comment: "Core task kind")
    }

    var body: some View {
        let title = title, tone = dispatchTone(task.tone ?? "")
        let facts = [task.displayedExpertName, task.routingPillText].compactMap { $0 }.filter { !$0.isEmpty && $0 != title }.joined(separator: " · ")
        HStack(alignment: .top, spacing: 10) {
            Circle().fill(tone).frame(width: 7, height: 7).padding(.top, 7).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: title).font(.body).lineLimit(2)
                    Spacer(minLength: 4)
                    Text(verbatim: task.status_text ?? task.state).font(.footnote.weight(.medium)).foregroundStyle(tone)
                }
                if !facts.isEmpty {
                    Text(verbatim: facts).font(.caption).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(1).truncationMode(.middle)
                }
                AppleTaskAssignmentLabel(detail: task.assignmentDetail(locale: locale))
                if task.waiting_for_coordinator == true {
                    Text(AppleWorkerText(locale)("coordinatorHint")).font(.footnote).foregroundStyle(DesignTokens.contentColor)
                } else if let step = task.current_step, !step.isEmpty, step != title {
                    Text(verbatim: step).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(4)
                }
                if let actions = task.actions, !actions.isEmpty {
                    AppleBadgeFlowLayout(spacing: 8) {
                        ForEach(actions) { action in Button(action.label) { choose(action) }.buttonStyle(NolaSecondaryButtonStyle()) }
                    }
                    .font(.subheadline.weight(.medium)).controlSize(.small).disabled(model.busyID != nil).padding(.top, 4)
                }
                if let failure = model.failure, failure.id == task.id {
                    Text(verbatim: failure.text).font(.footnote).foregroundStyle(DesignTokens.dangerColor).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .padding(.vertical, 4)
        .accessibilityIdentifier("inspector.task.\(task.id)")
    }
}

/// A patch by file. Long lines scroll, so that the columns of code stay readable on a phone.
private struct IOSDispatchChanges: View {
    let title: String
    let report: IOSDispatchModel.Report
    @Environment(\.dismiss) private var dismiss
    @State private var chosen: [String: Bool] = [:]

    var body: some View {
        let files = report.files ?? []
        NavigationStack {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    // A computer with an older version sends the patch without the list.
                    if files.isEmpty { code(report.diff_patch.isEmpty ? report.git_status : report.diff_patch) }
                    ForEach(files) { file in
                        // A few files are read at once. A long list stays an overview.
                        let open = chosen[file.id] ?? (files.count <= 3)
                        row(file, open: open)
                        if open {
                            let lines = file.body
                            if lines.isEmpty {
                                Text(verbatim: file.remark).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor)
                                    .padding(.horizontal, 16).padding(.bottom, 14)
                            } else { code(lines) }
                        }
                        Divider().padding(.leading, 16)
                    }
                    if let check = report.verify_output, !check.isEmpty { code(check).padding(.top, 16) }
                }
                .padding(.vertical, 8)
            }
            .background(DesignTokens.surfaceColor)
            .navigationTitle(title).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L10n.close) { dismiss() } } }
        }
        .presentationDetents([.medium, .large]).presentationDragIndicator(.visible)
    }

    private func row(_ file: AppleChangedFile, open: Bool) -> some View {
        Button {
            withAnimation(DesignTokens.disclosureAnimation) { chosen[file.id] = !open }
        } label: {
            HStack(spacing: 12) {
                Text(verbatim: file.mark).font(.caption2.weight(.semibold)).foregroundStyle(tone(file.tone)).frame(width: 22, height: 22)
                    .background(tone(file.tone).opacity(0.13), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: file.name).font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor).lineLimit(1)
                    if !file.folder.isEmpty {
                        Text(verbatim: file.folder).font(.caption).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(1).truncationMode(.head)
                    }
                }
                Spacer(minLength: 8)
                HStack(spacing: 5) {
                    if file.added > 0 { Text(verbatim: "+\(file.added)").foregroundStyle(DesignTokens.successColor) }
                    if file.removed > 0 { Text(verbatim: "−\(file.removed)").foregroundStyle(DesignTokens.dangerColor) }
                }
                .font(.caption.weight(.medium)).monospacedDigit()
                Image(systemName: "chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
                    .rotationEffect(.degrees(open ? 180 : 0))
            }
            .padding(.horizontal, 16).frame(minHeight: 52).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityValue(Text(verbatim: file.state))
    }

    private func tone(_ name: String) -> Color {
        switch name {
        case "added": DesignTokens.successColor
        case "modified": DesignTokens.warningColor
        case "deleted", "conflicted": DesignTokens.dangerColor
        default: DesignTokens.secondaryContentColor
        }
    }

    private func code(_ text: String) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Text(text.split(separator: "\n", omittingEmptySubsequences: false).reduce(into: AttributedString()) { text, line in
                var part = AttributedString((text.characters.isEmpty ? "" : "\n") + String(line))
                if line.hasPrefix("+") { part.foregroundColor = DesignTokens.successColor }
                else if line.hasPrefix("-") { part.foregroundColor = DesignTokens.dangerColor }
                else if line.hasPrefix("@@") { part.foregroundColor = DesignTokens.secondaryContentColor }
                text += part
            })
            .font(.caption.monospaced()).fixedSize().textSelection(.enabled).padding(.horizontal, 16).padding(.bottom, 12)
        }
    }
}

/// Above the composer: other agents still work, or a result waits for a decision.
struct IOSDispatchHint: View {
    let observation: IOSRemoteTaskObservation
    let conversationID: String
    let open: () -> Void
    @State private var run: AppleDispatchedTask.Run?

    var body: some View {
        Group {
            if let run {
                Button(action: open) {
                    HStack(spacing: 6) {
                        Circle().fill(dispatchTone(run.tone)).frame(width: 6, height: 6)
                        Text(verbatim: dispatchText("dispatch.title", "Delegated work") + " " + (run.count ?? run.status)).lineLimit(1).monospacedDigit()
                    }
                    .font(.caption.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                    .padding(.horizontal, 10).frame(minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .accessibilityIdentifier("chat.composer.dispatch")
            }
        }
        .onReceive(observation.$latestEvent) { event in
            let next = event?.conversationId == conversationID ? event?.items.lazy.compactMap(\.view).first(where: \.isOpen)?.run : nil
            if run != next { run = next }
        }
    }
}

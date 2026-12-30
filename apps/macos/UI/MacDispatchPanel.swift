// SPDX-License-Identifier: AGPL-3.0-only
// Work handed to other agents. Core writes every text and decides which actions
// fit, so this panel only lays them out.
import SwiftUI

nonisolated struct MacDispatchItem: Decodable, Identifiable, Equatable, Sendable {
    struct Presentation: Decodable, Equatable, Sendable {
        let status, tone, agent: String
        let progress, files: String?
        let notice: AppleDispatchedTask.Notice?
        let actions: [AppleCoreAction]
    }

    let id, title: String
    let output_summary: String?
    let insertions, deletions: Int
    let view: Presentation

    /// It works or waits for a decision.
    var isOpen: Bool { ["active", "waiting", "attention"].contains(view.tone) }

    func offers(_ action: String) -> AppleCoreAction? { view.actions.first { $0.id == action } }
}

nonisolated struct MacDispatchRun: Decodable, Identifiable, Equatable, Sendable {
    struct Head: Decodable, Equatable, Sendable {
        struct Presentation: Decodable, Equatable, Sendable {
            let status, tone: String
            let count: String?
            let actions: [AppleCoreAction]
        }

        let id, title: String
        let view: Presentation
    }

    let run: Head
    let work_items: [MacDispatchItem]
    var id: String { run.id }
}

/// Whose delegated work a list shows.
nonisolated enum MacDispatchScope: Equatable, Sendable {
    case workspace(String), conversation(String)

    var arguments: [String: String] {
        switch self {
        case .workspace(let path): ["workspace_root": path]
        case .conversation(let id): ["conversation_id": id]
        }
    }
}

/// The changes of one item, by file.
nonisolated struct MacDispatchDiff: Identifiable, Equatable, Sendable {
    struct File: Identifiable, Equatable, Sendable {
        let file: AppleChangedFile
        let hunks: [MacParsedDiffHunk]
        var id: String { file.id }
    }

    let itemID, title, fallback: String
    let verifyOutput: String?
    let files: [File]
    var id: String { itemID }

    init(itemID: String, title: String, changes: [AppleChangedFile], fallback: String, verifyOutput: String? = nil) {
        (self.itemID, self.title, self.fallback, self.verifyOutput) = (itemID, title, fallback, verifyOutput)
        files = changes.map { File(file: $0, hunks: MacUnifiedDiffParser.parse($0.patch)) }
    }
}

@MainActor
@Observable
final class MacDispatchModel {
    private(set) var runs: [MacDispatchRun] = []
    private(set) var busyID: String?
    private(set) var failure: (id: String, text: String)?
    var diff: MacDispatchDiff?
    private var scope: MacDispatchScope?
    private var revision = 0

    /// Something runs or waits for a decision.
    var needsAttention: Bool {
        runs.contains { $0.work_items.contains(where: \.isOpen) }
    }

    private nonisolated static func command(_ type: String, _ arguments: [String: String]) throws -> Data {
        var body = arguments
        body["type"] = type
        body["locale"] = Locale.preferredLanguages.first ?? "en"
        return try JSONSerialization.data(withJSONObject: body)
    }

    func load(_ next: MacDispatchScope, client: any MacActivityApplicationClient) async {
        if scope != next { (scope, runs, diff, failure) = (next, [], nil, nil) }
        revision += 1
        let expected = revision
        nonisolated struct Page: Decodable, Sendable { let runs: [MacDispatchRun] }
        do {
            let page = try await Task.detached {
                try JSONDecoder().decode(Page.self, from: client.executeRawCommand(Self.command("orchestration_list", next.arguments)))
            }.value
            guard expected == revision, !Task.isCancelled else { return }
            if runs != page.runs { runs = page.runs }
            if failure?.id == "__load__" { failure = nil }
            if let open = diff?.itemID, !runs.contains(where: { $0.work_items.contains { $0.id == open && $0.offers("diff") != nil } }) { diff = nil }
        } catch {
            // Keep what is shown when a background refresh fails; surface errors when nothing is loaded yet.
            guard expected == revision, !Task.isCancelled else { return }
            if runs.isEmpty { failure = ("__load__", error.localizedDescription) }
        }
    }

    func showDiff(_ item: MacDispatchItem, client: any MacActivityApplicationClient) async {
        if diff?.itemID == item.id { diff = nil; return }
        nonisolated struct Report: Decodable, Sendable { let files: [AppleChangedFile]; let git_status: String; let verify_output: String? }
        failure = nil
        busyID = item.id
        defer { busyID = nil }
        do {
            diff = try await Task.detached {
                let report = try JSONDecoder().decode(Report.self, from: client.executeRawCommand(Self.command("orchestration_diff", ["work_id": item.id])))
                return MacDispatchDiff(itemID: item.id, title: item.title, changes: report.files, fallback: report.git_status, verifyOutput: report.verify_output)
            }.value
        } catch { failure = (item.id, error.localizedDescription) }
    }

    /// True when Core accepted the action.
    func perform(_ action: String, id: String, prompt: String? = nil, client: any MacActivityApplicationClient) async -> Bool {
        guard busyID == nil else { return false }
        busyID = id
        failure = nil
        defer { busyID = nil }
        var arguments = [(action == "cancel" ? "run_id" : "work_id"): id]
        arguments["prompt"] = prompt
        let (type, body) = (action == "continue" ? "orchestration_followup" : "orchestration_\(action)", arguments)
        do {
            _ = try await Task.detached { try client.executeRawCommand(Self.command(type, body)) }.value
        } catch {
            failure = (id, error.localizedDescription)
            return false
        }
        if let scope { await load(scope, client: client) }
        return true
    }
}

func dispatchText(_ key: String) -> String {
    Bundle.main.localizedString(forKey: "mac.dispatch.\(key)", value: nil, table: nil)
}

func dispatchTone(_ tone: String) -> Color {
    switch tone {
    case "active": MacDesignColor.info
    case "waiting", "attention": MacDesignColor.warning
    case "success": MacDesignColor.success
    case "danger": MacDesignColor.danger
    default: .secondary
    }
}

struct MacDispatchPanel: View {
    let model: MacDispatchModel
    let client: any MacActivityApplicationClient
    var isBlocked = false
    /// In a pane of its own the list scrolls. In the inspector it is part of the page.
    var scrolls = true
    let onMerged: () async -> Void

    @State private var continuingID: String?
    @State private var instruction = ""
    @State private var confirming: AppleCoreAction?
    @State private var confirmingID = ""

    var body: some View {
        Group {
            if scrolls {
                ScrollView { list }
                    .scrollBounceBehavior(.basedOnSize)
                    // As high as its rows, and scrolling beyond that.
                    .frame(maxHeight: 360).fixedSize(horizontal: false, vertical: true)
            } else { list }
        }
        .confirmsCoreAction($confirming) { perform($0.id, confirmingID) }
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 14) {
            if model.runs.isEmpty, let failure = model.failure, failure.id == "__load__" {
                Text(failure.text).font(.system(size: 12)).foregroundStyle(MacDesignColor.danger)
            }
            ForEach(model.runs) { run in
                VStack(alignment: .leading, spacing: 0) {
                    runHeader(run.run)
                    ForEach(run.work_items) { item in
                        Divider().padding(.leading, 17)
                        row(item)
                    }
                }
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
    }

    private func perform(_ action: String, _ id: String, prompt: String? = nil) {
        guard !isBlocked else { return }
        Task {
            guard await model.perform(action, id: id, prompt: prompt, client: client) else { return }
            if action == "continue" { (continuingID, instruction) = (nil, "") }
            if action == "merge" { await onMerged() }
        }
    }

    private func choose(_ action: AppleCoreAction, _ id: String) {
        if action.confirm == nil { perform(action.id, id) } else { (confirming, confirmingID) = (action, id) }
    }

    private func choose(_ action: AppleCoreAction, _ item: MacDispatchItem) {
        switch action.id {
        case "diff": Task { await model.showDiff(item, client: client) }
        case "continue": (continuingID, instruction) = (continuingID == item.id ? nil : item.id, "")
        default: choose(action, item.id)
        }
    }

    private func runHeader(_ run: MacDispatchRun.Head) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 8) {
                Text(run.title).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                Spacer(minLength: 6)
                HStack(spacing: 5) {
                    Text(run.view.status).foregroundStyle(dispatchTone(run.view.tone))
                    if let count = run.view.count { Text(verbatim: count).monospacedDigit().foregroundStyle(.secondary) }
                }
                .font(.system(size: 11, weight: .medium))
                ForEach(run.view.actions) { action in
                    Button { choose(action, run.id) } label: { Image(systemName: "stop.circle").font(.system(size: 13)) }
                        .macToolbarIcon().help(action.label).accessibilityLabel(action.label).disabled(isBlocked || model.busyID != nil)
                }
            }
            .frame(minHeight: 28)
            if let failure = model.failure, failure.id == run.id { failureText(failure.text) }
        }
    }

    private func row(_ item: MacDispatchItem) -> some View {
        let view = item.view, tone = dispatchTone(view.tone)
        return HStack(alignment: .top, spacing: 9) {
            Image(systemName: "circle.fill").font(.system(size: 7)).foregroundStyle(tone)
                .symbolEffect(.pulse, options: .repeating, isActive: view.tone == "active")
                .frame(width: 8, height: 15).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(item.title).font(.system(size: 12, weight: .medium)).lineLimit(2)
                    Spacer(minLength: 4)
                    Text(view.status).font(.system(size: 11, weight: .medium)).foregroundStyle(tone)
                }
                facts(item)
                if let notice = view.notice {
                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                        Text(notice.text).lineLimit(4).textSelection(.enabled)
                        if let at = notice.at_ms { Text(Date(timeIntervalSince1970: Double(at) / 1000), style: .time).monospacedDigit() }
                    }
                    .font(.system(size: 11)).foregroundStyle(dispatchTone(notice.tone)).help(notice.detail ?? "")
                } else if view.tone != "active", let summary = item.output_summary, !summary.isEmpty {
                    Text(summary).font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(3).textSelection(.enabled)
                }
                if !view.actions.isEmpty { actions(item) }
                if let failure = model.failure, failure.id == item.id { failureText(failure.text) }
                if continuingID == item.id { continueField(item) }
            }
        }
        .padding(.vertical, 9)
        .contentShape(Rectangle())
    }

    private func facts(_ item: MacDispatchItem) -> some View {
        HStack(spacing: 5) {
            Text([item.view.agent, item.view.progress, item.view.files].compactMap { $0 }.joined(separator: " · ")).lineLimit(1).truncationMode(.middle)
            if item.view.files != nil {
                if item.insertions > 0 { Text(verbatim: "+\(item.insertions)").foregroundStyle(MacDesignColor.success) }
                if item.deletions > 0 { Text(verbatim: "−\(item.deletions)").foregroundStyle(MacDesignColor.danger) }
            }
        }
        .font(.system(size: 11)).monospacedDigit().foregroundStyle(.secondary)
    }

    private func actions(_ item: MacDispatchItem) -> some View {
        // The first two fit next to each other in the narrow pane.
        let safe = item.view.actions.filter { $0.id != "discard" }
        let hidden = Array(safe.dropFirst(2)) + [item.offers("discard")].compactMap { $0 }
        return HStack(spacing: 6) {
            ForEach(safe.prefix(2)) { action in
                if action.id == "merge" {
                    Button(action.label) { choose(action, item) }.buttonStyle(.nolaProminent)
                } else {
                    Button(action.label) { choose(action, item) }.buttonStyle(MacActionButtonStyle(
                        isSelected: action.id == "diff" ? model.diff?.itemID == item.id : continuingID == item.id))
                }
            }
            if !hidden.isEmpty {
                Menu {
                    ForEach(hidden) { action in
                        Button(action.label, role: action.id == "discard" ? .destructive : nil) { choose(action, item) }
                    }
                } label: { Image(systemName: "ellipsis") }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                    .help(dispatchText("more")).accessibilityLabel(dispatchText("more"))
            }
            if model.busyID == item.id { ProgressView().controlSize(.mini) }
        }
        .controlSize(.small).font(.system(size: 11)).disabled(isBlocked || model.busyID != nil).padding(.top, 2)
    }

    private func continueField(_ item: MacDispatchItem) -> some View {
        let text = instruction.trimmingCharacters(in: .whitespacesAndNewlines)
        return HStack(alignment: .bottom, spacing: 6) {
            TextField(dispatchText("continue_hint"), text: $instruction, axis: .vertical)
                .textFieldStyle(.plain).font(.system(size: 12)).lineLimit(1...5)
                .onSubmit { if !text.isEmpty { perform("continue", item.id, prompt: text) } }
                .onExitCommand { continuingID = nil }
            Button { perform("continue", item.id, prompt: text) } label: {
                Image(systemName: "arrow.up.circle.fill")
                    .font(.system(size: 16))
                    .foregroundStyle((text.isEmpty || isBlocked || model.busyID != nil) ? AnyShapeStyle(.tertiary) : AnyShapeStyle(MacDesignColor.primaryAction))
            }
                .buttonStyle(.plain).disabled(text.isEmpty || isBlocked || model.busyID != nil).accessibilityLabel(String(localized: "Send"))
        }
        .padding(.horizontal, 9).padding(.vertical, 6)
        .background(MacDesignColor.canvas, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).stroke(MacDesignColor.hairline, lineWidth: 1))
    }

    private func failureText(_ text: String) -> some View {
        Text(text).font(.system(size: 11)).foregroundStyle(MacDesignColor.danger).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
    }
}

/// Above the composer: other agents still work, or a result waits for a decision.
struct MacDispatchHint: View {
    @Environment(\.colorScheme) private var colorScheme
    let model: MacDispatchModel
    let open: () -> Void

    private var run: MacDispatchRun.Head.Presentation? {
        model.runs.first { $0.work_items.contains(where: \.isOpen) }?.run.view
    }

    var body: some View {
        if let run {
            Button(action: open) {
                HStack(spacing: 6) {
                    Circle().fill(dispatchTone(run.tone)).frame(width: 6, height: 6)
                    Text(verbatim: dispatchText("title") + " " + (run.count ?? run.status)).lineLimit(1).monospacedDigit()
                }
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.92) : Color.primary)
                .padding(.horizontal, 10).frame(height: 26)
                .background(MacDesignColor.panel, in: Capsule(style: .continuous))
                .overlay(Capsule(style: .continuous).strokeBorder(MacDesignColor.glassRim))
                .contentShape(Capsule(style: .continuous))
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("mac-composer-dispatch")
            .frame(maxWidth: .infinity, alignment: .leading)
            .transition(.opacity)
        }
    }
}

/// The changes of one item next to the list.
struct MacDispatchDiffDetail: View {
    let diff: MacDispatchDiff
    let close: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Text(diff.title).font(.system(size: 12.5, weight: .semibold)).lineLimit(1)
                Spacer(minLength: 8)
                Button(action: close) { Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)) }
                    .macToolbarIcon().help(String(localized: "Dismiss")).accessibilityLabel(String(localized: "Dismiss"))
            }
            .padding(.horizontal, 14).padding(.vertical, 10).background(MacDesignColor.panel)
            Divider()
            if diff.files.isEmpty {
                Text(verbatim: diff.fallback).font(.system(size: 12, design: .monospaced)).foregroundStyle(.secondary).textSelection(.enabled)
                    .padding(14).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            } else {
                GeometryReader { viewport in
                    ScrollView([.horizontal, .vertical]) {
                        LazyVStack(alignment: .leading, spacing: 0) {
                            ForEach(diff.files) { entry in
                                HStack(spacing: 8) {
                                    Text(verbatim: entry.file.path).font(.system(size: 11.5, weight: .semibold, design: .monospaced)).textSelection(.enabled)
                                    if entry.file.added > 0 { Text(verbatim: "+\(entry.file.added)").foregroundStyle(MacDesignColor.success) }
                                    if entry.file.removed > 0 { Text(verbatim: "−\(entry.file.removed)").foregroundStyle(MacDesignColor.danger) }
                                }
                                .font(.system(size: 11, weight: .medium).monospacedDigit())
                                .padding(.horizontal, 12).padding(.top, entry.id == diff.files.first?.id ? 10 : 18).padding(.bottom, 6)
                                .help(entry.file.state)
                                if entry.hunks.isEmpty {
                                    Text(verbatim: entry.file.remark).font(.system(size: 11.5)).foregroundStyle(.secondary).padding(.horizontal, 12)
                                }
                                ForEach(entry.hunks) { hunk in
                                    MacDiffHunkHeaderBar(hunk: hunk, isCopied: false) {
                                        NSPasteboard.general.clearContents()
                                        NSPasteboard.general.setString(hunk.rawText, forType: .string)
                                    }
                                    ForEach(hunk.lines) { MacDiffLineRow(line: $0, wrapLines: false) }
                                }
                            }
                            if let check = diff.verifyOutput?.trimmingCharacters(in: .whitespacesAndNewlines), !check.isEmpty {
                                Divider().padding(.top, 12)
                                Text(verbatim: check)
                                    .font(.system(size: 11.5, design: .monospaced))
                                    .foregroundStyle(.secondary)
                                    .textSelection(.enabled)
                                    .padding(12)
                            }
                        }
                        .padding(.bottom, 20).frame(minWidth: viewport.size.width, alignment: .topLeading)
                    }
                    .defaultScrollAnchor(.topLeading)
                }
            }
        }
        .background(MacDesignColor.canvas)
    }
}

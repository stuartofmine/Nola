// SPDX-License-Identifier: AGPL-3.0-only
// Work handed to other agents. Core writes every text and decides which actions
// fit, so this panel only lays them out.
import SwiftUI

nonisolated struct MacDispatchItem: Decodable, Identifiable, Equatable, Sendable {
    struct Notice: Decodable, Equatable, Sendable {
        let text, tone: String
        let at_ms: Int64?
        let detail: String?
    }

    struct Presentation: Decodable, Equatable, Sendable {
        let status, tone, agent: String
        let progress, files: String?
        let notice: Notice?
        let actions: [AppleCoreAction]
    }

    let id, title: String
    let output_summary: String?
    let insertions, deletions: Int
    let view: Presentation

    func offers(_ action: String) -> AppleCoreAction? { view.actions.first { $0.id == action } }
}

nonisolated struct MacDispatchRun: Decodable, Identifiable, Equatable, Sendable {
    struct Head: Decodable, Equatable, Sendable {
        struct Presentation: Decodable, Equatable, Sendable {
            let status, tone: String
            let done, total: Int
            let actions: [AppleCoreAction]
        }

        let id, title: String
        let view: Presentation
    }

    let run: Head
    let work_items: [MacDispatchItem]
    var id: String { run.id }
}

/// The changes of one item, by file.
nonisolated struct MacDispatchDiff: Equatable, Sendable {
    struct File: Identifiable, Equatable, Sendable {
        let id: Int
        let path: String
        let hunks: [MacParsedDiffHunk]
    }

    let itemID, title, fallback: String
    let files: [File]

    init(itemID: String, title: String, patch: String, fallback: String) {
        (self.itemID, self.title, self.fallback) = (itemID, title, fallback)
        var chunks: [[Substring]] = []
        for line in patch.split(separator: "\n", omittingEmptySubsequences: false) {
            if line.hasPrefix("diff --git ") { chunks.append([line]) } else if !chunks.isEmpty { chunks[chunks.count - 1].append(line) }
        }
        files = chunks.enumerated().map { index, lines in
            let head = lines.prefix { !$0.hasPrefix("@@") }
            let named = head.first { $0.hasPrefix("+++ b/") } ?? head.first { $0.hasPrefix("--- a/") }
            let path = named.map { String($0.dropFirst(6)) } ?? lines[0].components(separatedBy: " b/").last ?? ""
            return File(id: index, path: path, hunks: MacUnifiedDiffParser.parse(lines.joined(separator: "\n")))
        }
    }
}

@MainActor
@Observable
final class MacDispatchModel {
    private(set) var runs: [MacDispatchRun] = []
    private(set) var busyID: String?
    private(set) var failure: (id: String, text: String)?
    var diff: MacDispatchDiff?
    private var workspace = ""
    private var revision = 0

    /// Something runs or waits for a decision.
    var needsAttention: Bool {
        runs.contains { $0.work_items.contains { ["active", "waiting", "attention"].contains($0.view.tone) } }
    }

    private nonisolated static func command(_ type: String, _ arguments: [String: String]) throws -> Data {
        var body = arguments
        body["type"] = type
        body["locale"] = Locale.preferredLanguages.first ?? "en"
        return try JSONSerialization.data(withJSONObject: body)
    }

    func load(_ path: String, client: any MacActivityApplicationClient) async {
        if workspace != path { (workspace, runs, diff, failure) = (path, [], nil, nil) }
        revision += 1
        let expected = revision
        struct Page: Decodable, Sendable { let runs: [MacDispatchRun] }
        let page = try? await Task.detached {
            try JSONDecoder().decode(Page.self, from: client.executeRawCommand(Self.command("orchestration_list", ["workspace_root": path])))
        }.value
        // Keep what is shown when a read fails. The next change reads again.
        guard expected == revision, !Task.isCancelled, let page else { return }
        if runs != page.runs { runs = page.runs }
        if let open = diff?.itemID, !runs.contains(where: { $0.work_items.contains { $0.id == open && $0.offers("diff") != nil } }) { diff = nil }
    }

    func showDiff(_ item: MacDispatchItem, client: any MacActivityApplicationClient) async {
        if diff?.itemID == item.id { diff = nil; return }
        struct Report: Decodable, Sendable { let diff_patch, git_status: String }
        failure = nil
        busyID = item.id
        defer { busyID = nil }
        do {
            diff = try await Task.detached {
                let report = try JSONDecoder().decode(Report.self, from: client.executeRawCommand(Self.command("orchestration_diff", ["work_id": item.id])))
                return MacDispatchDiff(itemID: item.id, title: item.title, patch: report.diff_patch, fallback: report.git_status)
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
        await load(workspace, client: client)
        return true
    }
}

private func dispatchText(_ key: String) -> String {
    Bundle.main.localizedString(forKey: "mac.dispatch.\(key)", value: nil, table: nil)
}

private func dispatchTone(_ tone: String) -> Color {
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
    let isBlocked: Bool
    let onMerged: () async -> Void

    @State private var continuingID: String?
    @State private var instruction = ""
    @State private var confirming: AppleCoreAction?
    @State private var confirmingID = ""

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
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
        .scrollBounceBehavior(.basedOnSize)
        // As high as its rows, and scrolling beyond that.
        .frame(maxHeight: 360).fixedSize(horizontal: false, vertical: true)
        .confirmsCoreAction($confirming) { perform($0.id, confirmingID) }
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
                    if run.view.total > 1 { Text(verbatim: "\(run.view.done)/\(run.view.total)").monospacedDigit().foregroundStyle(.secondary) }
                }
                .font(.system(size: 11, weight: .medium))
                ForEach(run.view.actions) { action in
                    Button { choose(action, run.id) } label: { Image(systemName: "stop.circle").font(.system(size: 13)) }
                        .macToolbarIcon().help(action.label).accessibilityLabel(action.label).disabled(model.busyID != nil)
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
            if item.view.files != nil, item.insertions + item.deletions > 0 {
                Text(verbatim: "+\(item.insertions)").foregroundStyle(MacDesignColor.success)
                Text(verbatim: "−\(item.deletions)").foregroundStyle(MacDesignColor.danger)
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
            Button { perform("continue", item.id, prompt: text) } label: { Image(systemName: "arrow.up.circle.fill").font(.system(size: 16)) }
                .buttonStyle(.plain).disabled(text.isEmpty || model.busyID != nil).accessibilityLabel(String(localized: "Send"))
        }
        .padding(.horizontal, 9).padding(.vertical, 6)
        .background(MacDesignColor.canvas, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).stroke(MacDesignColor.hairline, lineWidth: 1))
    }

    private func failureText(_ text: String) -> some View {
        Text(text).font(.system(size: 11)).foregroundStyle(MacDesignColor.danger).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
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
                            ForEach(diff.files) { file in
                                Text(verbatim: file.path).font(.system(size: 11.5, weight: .semibold, design: .monospaced)).textSelection(.enabled)
                                    .padding(.horizontal, 12).padding(.top, file.id == 0 ? 10 : 18).padding(.bottom, 6)
                                ForEach(file.hunks) { hunk in
                                    MacDiffHunkHeaderBar(hunk: hunk, isCopied: false) {
                                        NSPasteboard.general.clearContents()
                                        NSPasteboard.general.setString(hunk.rawText, forType: .string)
                                    }
                                    ForEach(hunk.lines) { MacDiffLineRow(line: $0, wrapLines: false) }
                                }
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

// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Provides a modern native review, staging, diff, commit, and push workspace for Git repositories.

import AppKit
import SwiftUI

private func macWorkspaceReviewText(_ key: String, _ fallback: String) -> String {
    let keyed = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    guard keyed == key else { return keyed }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

private func macGitStatusText(_ value: String) -> String {
    switch value.lowercased() {
    case "conflict", "conflicted": return macWorkspaceReviewText("mac.workspace.status.conflict", "Conflict")
    case "modified": return macWorkspaceReviewText("mac.workspace.status.modified", "Modified")
    case "added": return macWorkspaceReviewText("mac.workspace.status.added", "Added")
    case "deleted": return macWorkspaceReviewText("mac.workspace.status.deleted", "Deleted")
    case "renamed": return macWorkspaceReviewText("mac.workspace.status.renamed", "Renamed")
    case "copied": return macWorkspaceReviewText("mac.workspace.status.copied", "Copied")
    case "untracked", "new": return macWorkspaceReviewText("mac.workspace.status.untracked", "Untracked")
    case "staged": return macWorkspaceReviewText("mac.workspace.status.staged", "Staged")
    default: return value
    }
}

private func macGitStatusBadgeColor(for change: MacGitChange) -> Color {
    if change.isConflict { return MacDesignColor.danger }
    if change.isUntracked { return MacDesignColor.success }
    switch change.statusLetter {
    case "A", "U": return MacDesignColor.success
    case "D": return MacDesignColor.danger
    case "R", "C": return MacDesignColor.info
    case "M": return MacDesignColor.warning
    default: return MacDesignColor.warning
    }
}

struct MacWorkspaceReviewRoute: Codable, Hashable {
    let path: String
}

struct MacWorkspaceSnapshotToken: Equatable {
    let generation: UInt64
    let path: String

    func isCurrent(generation currentGeneration: UInt64, activePath: String, isCancelled: Bool) -> Bool {
        !isCancelled && generation == currentGeneration && path == activePath
    }
}

// MARK: - Structured Diff Parser

nonisolated struct MacParsedDiffLine: Identifiable, Equatable, Sendable {
    enum Kind: Equatable, Sendable {
        case context
        case addition
        case deletion
        case meta
    }

    let id: Int
    let kind: Kind
    let oldLineNumber: Int?
    let newLineNumber: Int?
    let text: String
}

nonisolated struct MacParsedDiffHunk: Identifiable, Equatable, Sendable {
    let id: Int
    let rangeHeader: String
    let contextHeader: String
    let oldStart: Int
    let newStart: Int
    let lines: [MacParsedDiffLine]
    let rawText: String
}

nonisolated enum MacUnifiedDiffParser {
    static func parse(_ rawDiff: String) -> [MacParsedDiffHunk] {
        guard !rawDiff.isEmpty else { return [] }
        let rawLines = rawDiff.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var hunks: [MacParsedDiffHunk] = []
        var currentRange = ""
        var currentContext = ""
        var currentOldStart = 0
        var currentNewStart = 0
        var oldLine = 0
        var newLine = 0
        var currentLines: [MacParsedDiffLine] = []
        var currentRawLines: [String] = []
        var inHunk = false
        var lineID = 0

        func flushHunk() {
            guard inHunk else { return }
            hunks.append(
                MacParsedDiffHunk(
                    id: hunks.count,
                    rangeHeader: currentRange,
                    contextHeader: currentContext,
                    oldStart: currentOldStart,
                    newStart: currentNewStart,
                    lines: currentLines,
                    rawText: currentRawLines.joined(separator: "\n")
                )
            )
            currentLines = []
            currentRawLines = []
            inHunk = false
        }

        for rawLine in rawLines {
            if rawLine.hasPrefix("@@ ") {
                flushHunk()
                let parsed = parseHunkHeader(rawLine)
                currentRange = parsed.rangeHeader
                currentContext = parsed.contextHeader
                currentOldStart = parsed.oldStart
                currentNewStart = parsed.newStart
                oldLine = parsed.oldStart
                newLine = parsed.newStart
                currentRawLines = [rawLine]
                inHunk = true
                continue
            }

            if !inHunk {
                // Skip raw git diff boilerplate headers (`diff --git`, `index`, `---`, `+++`, mode lines).
                if isBoilerplateHeader(rawLine) || rawLine.isEmpty {
                    continue
                }
                continue
            }

            // If another file header appears unexpectedly, finish current hunk.
            if rawLine.hasPrefix("diff --git ") {
                flushHunk()
                continue
            }

            currentRawLines.append(rawLine)
            if rawLine.hasPrefix("+") {
                currentLines.append(
                    MacParsedDiffLine(
                        id: lineID,
                        kind: .addition,
                        oldLineNumber: nil,
                        newLineNumber: newLine,
                        text: String(rawLine.dropFirst())
                    )
                )
                newLine += 1
                lineID += 1
            } else if rawLine.hasPrefix("-") {
                currentLines.append(
                    MacParsedDiffLine(
                        id: lineID,
                        kind: .deletion,
                        oldLineNumber: oldLine,
                        newLineNumber: nil,
                        text: String(rawLine.dropFirst())
                    )
                )
                oldLine += 1
                lineID += 1
            } else if rawLine.hasPrefix("\\") {
                currentLines.append(
                    MacParsedDiffLine(
                        id: lineID,
                        kind: .meta,
                        oldLineNumber: nil,
                        newLineNumber: nil,
                        text: rawLine
                    )
                )
                lineID += 1
            } else if rawLine.hasPrefix(" ") {
                currentLines.append(
                    MacParsedDiffLine(
                        id: lineID,
                        kind: .context,
                        oldLineNumber: oldLine,
                        newLineNumber: newLine,
                        text: String(rawLine.dropFirst())
                    )
                )
                oldLine += 1
                newLine += 1
                lineID += 1
            } else if rawLine.isEmpty {
                // Trailing newline at end of diff output; skip if at EOF.
                continue
            } else {
                currentLines.append(
                    MacParsedDiffLine(
                        id: lineID,
                        kind: .context,
                        oldLineNumber: oldLine,
                        newLineNumber: newLine,
                        text: rawLine
                    )
                )
                oldLine += 1
                newLine += 1
                lineID += 1
            }
        }
        flushHunk()
        return hunks
    }

    private static func isBoilerplateHeader(_ line: String) -> Bool {
        line.hasPrefix("diff --git ")
            || line.hasPrefix("index ")
            || line.hasPrefix("--- ")
            || line.hasPrefix("+++ ")
            || line.hasPrefix("old mode ")
            || line.hasPrefix("new mode ")
            || line.hasPrefix("deleted file mode ")
            || line.hasPrefix("new file mode ")
            || line.hasPrefix("similarity index ")
            || line.hasPrefix("dissimilarity index ")
            || line.hasPrefix("rename from ")
            || line.hasPrefix("rename to ")
            || line.hasPrefix("copy from ")
            || line.hasPrefix("copy to ")
            || line.hasPrefix("Binary files ")
    }

    private static func parseHunkHeader(_ line: String) -> (rangeHeader: String, contextHeader: String, oldStart: Int, newStart: Int) {
        guard let closingRange = line.range(of: " @@", range: line.index(line.startIndex, offsetBy: 3)..<line.endIndex) else {
            return (line, "", 1, 1)
        }
        let rangeHeader = String(line[..<closingRange.upperBound])
        let contextHeader = String(line[closingRange.upperBound...]).trimmingCharacters(in: .whitespaces)
        let inner = line[line.index(line.startIndex, offsetBy: 3)..<closingRange.lowerBound]
        var oldStart = 1
        var newStart = 1
        for token in inner.split(separator: " ") {
            if token.hasPrefix("-") {
                let numberPart = token.dropFirst().split(separator: ",").first ?? ""
                oldStart = Int(numberPart) ?? 1
            } else if token.hasPrefix("+") {
                let numberPart = token.dropFirst().split(separator: ",").first ?? ""
                newStart = Int(numberPart) ?? 1
            }
        }
        return (rangeHeader, contextHeader, max(oldStart, 1), max(newStart, 1))
    }
}

// MARK: - Main Workspace Review View

struct MacWorkspaceReviewView: View {
    let route: MacWorkspaceReviewRoute
    @Environment(\.macActivityApplicationClient) private var activityClient

    @State private var activePath: String
    private struct CommitDraft {
        let subject: String
        let description: String
        let suggestion: String
    }

    @State private var commitDrafts: [String: CommitDraft] = [:]
    @State private var snapshotToken: MacWorkspaceSnapshotToken?
    @State private var snapshotGeneration: UInt64 = 0
    @State private var snapshot: MacGitWorkspaceSnapshot?
    @State private var worktrees: [MacGitWorktree] = []
    @State private var undoCount = 0
    @State private var redoCount = 0
    @State private var selectedChangeID: String?
    @State private var diff = ""
    @State private var parsedHunks: [MacParsedDiffHunk] = []
    @State private var loadedDiffKey: String?
    @State private var isLoadingDiff = false
    @State private var diffRequestID: UUID?
    @State private var isLoading = false
    @State private var isSuggestingCommit = false
    @State private var errorMessage: String?
    @State private var fileFilter = ""
    @State private var commitSubject = ""
    @State private var commitDescription = ""
    @State private var lastSuggestedCommitMessage = ""
    @State private var operation: GitOperation?
    @State private var feedback: MacGitOperationReceipt?
    @State private var discardTarget: MacGitChange?
    @State private var showsPushConfirmation = false
    @State private var showsNewWorktreeSheet = false
    @State private var newWorktreeBranch = ""
    @State private var worktreeCreationError: String?
    @State private var orchestrationRuns: [MacOrchestrationRun] = []
    @State private var orchestrationBusyID: String?
    @State private var showsOrchestrationBanner = true
    @State private var wrapDiffLines = false
    @State private var stagedSectionExpanded = true
    @State private var changesSectionExpanded = true
    @State private var untrackedSectionExpanded = true

    private struct MacOrchestrationWorkItem: Decodable, Identifiable, Hashable {
        let id: String
        let title: String
        let backend: String
        let status: String
        let branch: String?
    }

    private struct MacOrchestrationRun: Decodable, Identifiable, Hashable {
        let id: String
        let title: String
        let status: String
        let work_items: [MacOrchestrationWorkItem]
    }

    private struct MacOrchestrationListPayload: Decodable {
        let runs: [MacOrchestrationRun]
    }

    private enum GitOperation: Equatable {
        case commit, push, undo, redo, createWorktree, stage, unstage, discard
    }

    init(route: MacWorkspaceReviewRoute) {
        self.route = route
        _activePath = State(initialValue: route.path)
    }

    private var activeWorkspaceURL: URL {
        URL(fileURLWithPath: activePath, isDirectory: true)
    }

    private var selectedChange: MacGitChange? {
        guard let selectedChangeID else { return nil }
        return snapshot?.changes.first { $0.id == selectedChangeID }
    }

    private func filteredChanges(_ changes: [MacGitChange]) -> [MacGitChange] {
        let query = fileFilter.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return changes }
        return changes.filter { $0.path.localizedCaseInsensitiveContains(query) }
    }

    var body: some View {
        let token = snapshotToken
        VStack(spacing: 0) {
            if let snapshot {
                topHeaderBar(snapshot)
                Divider()
            }

            HSplitView {
                leftPane
                    .frame(minWidth: 270, idealWidth: 320, maxWidth: 440, maxHeight: .infinity)

                rightPane
                    .frame(minWidth: 520, maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(MacDesignColor.canvas)
        .navigationTitle(macWorkspaceReviewText("mac.workspace.title", "Workspace Changes"))
        .task(id: activePath) {
            await loadSnapshot()
            await loadOrchestrationRuns()
        }
        .onChange(of: selectedChangeID) { _, _ in
            Task { await loadDiff(force: false) }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacTurnCheckpointsDidChange)) { _ in
            Task { await refreshCheckpointCounts() }
        }
        .sheet(isPresented: $showsNewWorktreeSheet) {
            newWorktreeSheet
        }
        .confirmationDialog(
            macWorkspaceReviewText("mac.workspace.discard.confirm_title", "Discard changes to this file?"),
            isPresented: Binding(
                get: { discardTarget != nil },
                set: { if !$0 { discardTarget = nil } }
            ),
            titleVisibility: .visible
        ) {
            if let target = discardTarget {
                Button(
                    target.isUntracked
                        ? macWorkspaceReviewText("mac.workspace.discard.delete_file", "Delete Untracked File")
                        : macWorkspaceReviewText("mac.workspace.discard.confirm_action", "Discard Changes"),
                    role: .destructive
                ) {
                    discardTarget = nil
                    runMutation(token) { await discardFile(target) }
                }
            }
            Button(macWorkspaceReviewText("mac.workspace.cancel", "Cancel"), role: .cancel) {
                discardTarget = nil
            }
        } message: {
            if let target = discardTarget {
                Text(
                    target.isUntracked
                        ? String(
                            format: macWorkspaceReviewText(
                                "mac.workspace.discard.untracked_detail",
                                "“%@” will be permanently deleted from disk. This action cannot be undone."
                            ),
                            target.path
                        )
                        : String(
                            format: macWorkspaceReviewText(
                                "mac.workspace.discard.tracked_detail",
                                "All uncommitted edits in “%@” will be permanently reverted."
                            ),
                            target.path
                        )
                )
            }
        }
        .confirmationDialog(
            macWorkspaceReviewText("mac.workspace.push.confirm_title", "Push the current branch?"),
            isPresented: $showsPushConfirmation,
            titleVisibility: .visible
        ) {
            Button(macWorkspaceReviewText("mac.workspace.push", "Push")) { runMutation(token) { await push() } }
            Button(macWorkspaceReviewText("mac.workspace.cancel", "Cancel"), role: .cancel) {}
        } message: {
            Text(macWorkspaceReviewText("mac.workspace.push.confirm_detail", "The current branch will be published to its upstream remote."))
        }
    }

    // MARK: - Top Header Bar

    @ViewBuilder
    private func topHeaderBar(_ snapshot: MacGitWorkspaceSnapshot) -> some View {
        let token = snapshotToken
        HStack(spacing: 10) {
            // Repository name
            HStack(spacing: 6) {
                Image(systemName: "folder.fill")
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                Text(snapshot.repositoryURL.lastPathComponent)
                    .font(.system(size: 13, weight: .semibold))
                    .lineLimit(1)
                    .truncationMode(.middle)
            }

            // Branch / Worktree pill
            worktreeMenu(snapshot)

            // Ahead / Behind status badge
            divergenceBadge(snapshot)

            // Total changed files & insertions / deletions pill
            if !snapshot.changes.isEmpty {
                diffSummaryPill(snapshot)
            }

            Spacer(minLength: 8)

            // Multi-agent orchestration toggle pill (only when runs exist)
            if !orchestrationRuns.isEmpty {
                Button {
                    withAnimation(.easeInOut(duration: 0.16)) {
                        showsOrchestrationBanner.toggle()
                    }
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "person.2.wave.2")
                            .font(.system(size: 10.5, weight: .semibold))
                        Text(macWorkspaceReviewText("mac.workspace.orchestration", "Multi-Agent Runs"))
                            .font(.system(size: 11, weight: .medium))
                        Text(verbatim: "\(orchestrationRuns.count)")
                            .font(.system(size: 10, weight: .semibold, design: .monospaced))
                            .padding(.horizontal, 4)
                            .padding(.vertical, 1)
                            .background(MacDesignColor.brand.opacity(0.16), in: Capsule())
                    }
                    .padding(.horizontal, 8)
                    .frame(height: 24)
                    .background(
                        showsOrchestrationBanner
                            ? MacDesignColor.brand.opacity(0.12)
                            : Color.primary.opacity(0.05),
                        in: Capsule(style: .continuous)
                    )
                }
                .buttonStyle(.plain)
            }

            // Turn checkpoints
            checkpointControls

            Divider()
                .frame(height: 16)

            // Push button
            Button {
                guard !mutationBlocked, token == snapshotToken else { return }
                showsPushConfirmation = true
            } label: {
                HStack(spacing: 5) {
                    if operation == .push {
                        ProgressView().controlSize(.mini)
                    } else {
                        Image(systemName: "arrow.up.circle")
                            .font(.system(size: 11.5, weight: .semibold))
                    }
                    Text(macWorkspaceReviewText("mac.workspace.push", "Push"))
                        .font(.system(size: 11.5, weight: .medium))
                    if snapshot.aheadCount > 0 {
                        Text(verbatim: "\(snapshot.aheadCount)")
                            .font(.system(size: 10, weight: .semibold, design: .monospaced))
                            .monospacedDigit()
                            .padding(.horizontal, 4)
                            .padding(.vertical, 1)
                            .background(MacDesignColor.brand.opacity(0.16), in: Capsule())
                    }
                }
                .padding(.horizontal, 9)
                .frame(height: 24)
                .background(
                    snapshot.canPush ? MacDesignColor.brand.opacity(0.12) : Color.primary.opacity(0.04),
                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                )
                .foregroundStyle(snapshot.canPush ? MacDesignColor.brand : .secondary)
            }
            .buttonStyle(.plain)
            .disabled(mutationBlocked || !snapshot.canPush)
            .help(publishHelpText(snapshot))
            .accessibilityLabel(macWorkspaceReviewText("mac.workspace.push", "Push"))

            // Open repository in Finder
            Button {
                NSWorkspace.shared.open(snapshot.repositoryURL)
            } label: {
                Image(systemName: "folder")
                    .font(.system(size: 12))
            }
            .macToolbarIcon()
            .help(macWorkspaceReviewText("mac.workspace.open_repository", "Open Repository in Finder"))
            .accessibilityLabel(macWorkspaceReviewText("mac.workspace.open_repository", "Open Repository in Finder"))

            // Refresh
            Button(action: refresh) {
                if isLoading {
                    ProgressView().controlSize(.mini)
                } else {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 12))
                }
            }
            .macToolbarIcon()
            .disabled(mutationBlocked)
            .help(macWorkspaceReviewText("mac.workspace.refresh", "Refresh Changes"))
            .accessibilityLabel(macWorkspaceReviewText("mac.workspace.refresh", "Refresh Changes"))
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
        .background(MacDesignColor.panel)
    }

    @ViewBuilder
    private func divergenceBadge(_ snapshot: MacGitWorkspaceSnapshot) -> some View {
        if snapshot.aheadCount > 0 || snapshot.behindCount > 0 {
            HStack(spacing: 6) {
                if snapshot.aheadCount > 0 {
                    HStack(spacing: 2) {
                        Image(systemName: "arrow.up")
                            .font(.system(size: 9, weight: .bold))
                        Text(verbatim: "\(snapshot.aheadCount)")
                            .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                            .monospacedDigit()
                    }
                    .foregroundStyle(MacDesignColor.info)
                }
                if snapshot.behindCount > 0 {
                    HStack(spacing: 2) {
                        Image(systemName: "arrow.down")
                            .font(.system(size: 9, weight: .bold))
                        Text(verbatim: "\(snapshot.behindCount)")
                            .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                            .monospacedDigit()
                    }
                    .foregroundStyle(MacDesignColor.warning)
                }
            }
            .padding(.horizontal, 7)
            .frame(height: 22)
            .background(Color.primary.opacity(0.05), in: Capsule(style: .continuous))
        } else if snapshot.upstreamName != nil {
            Image(systemName: "checkmark.icloud")
                .font(.system(size: 11))
                .foregroundStyle(MacDesignColor.success)
                .help(macWorkspaceReviewText("mac.workspace.remote.current", "The remote is up to date."))
        }
    }

    private func diffSummaryPill(_ snapshot: MacGitWorkspaceSnapshot) -> some View {
        HStack(spacing: 6) {
            Text(
                String(
                    format: macWorkspaceReviewText("mac.workspace.summary.files_count", "%lld files"),
                    Int64(snapshot.uniqueChangedFileCount)
                )
            )
            .font(.system(size: 10.5, weight: .medium))
            .foregroundStyle(.secondary)
            if snapshot.totalAdditions > 0 {
                Text(verbatim: "+\(snapshot.totalAdditions)")
                    .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                    .monospacedDigit()
                    .foregroundStyle(MacDesignColor.success)
            }
            if snapshot.totalDeletions > 0 {
                Text(verbatim: "-\(snapshot.totalDeletions)")
                    .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                    .monospacedDigit()
                    .foregroundStyle(MacDesignColor.danger)
            }
        }
        .padding(.horizontal, 8)
        .frame(height: 22)
        .background(Color.primary.opacity(0.045), in: Capsule(style: .continuous))
    }

    // MARK: - Left Pane (File List + Commit Composer)

    @ViewBuilder
    private var leftPane: some View {
        let token = snapshotToken
        VStack(spacing: 0) {
            if let snapshot {
                // Search / Filter bar
                HStack(spacing: 6) {
                    Image(systemName: "magnifyingglass")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                    TextField(
                        macWorkspaceReviewText("mac.workspace.filter.placeholder", "Filter files…"),
                        text: $fileFilter
                    )
                    .textFieldStyle(.plain)
                    .font(.system(size: 12))
                    .accessibilityIdentifier("mac-git-file-filter")
                    if !fileFilter.isEmpty {
                        Button {
                            fileFilter = ""
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)
                        .help(macWorkspaceReviewText("mac.workspace.filter.clear", "Clear Filter"))
                    }
                }
                .padding(.horizontal, 9)
                .frame(height: 28)
                .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .stroke(MacDesignColor.hairline, lineWidth: 1)
                )
                .padding(.horizontal, 10)
                .padding(.vertical, 8)

                Divider()

                // Optional Multi-Agent Orchestration banner (outside file list)
                if !orchestrationRuns.isEmpty && showsOrchestrationBanner {
                    orchestrationBanner
                    Divider()
                }

                // File sections
                let staged = filteredChanges(snapshot.stagedChanges)
                let unstaged = filteredChanges(snapshot.workingTreeChanges)
                let untracked = filteredChanges(snapshot.untrackedChanges)
                let hasAnyFiltered = !staged.isEmpty || !unstaged.isEmpty || !untracked.isEmpty

                if snapshot.changes.isEmpty {
                    VStack(spacing: 8) {
                        Image(systemName: "checkmark.circle")
                            .font(.system(size: 24))
                            .foregroundStyle(MacDesignColor.success.opacity(0.8))
                        Text(macWorkspaceReviewText("mac.workspace.clean.title", "Workspace Is Clean"))
                            .font(.system(size: 12.5, weight: .semibold))
                        Text(macWorkspaceReviewText("mac.workspace.clean.detail", "Git reports no staged, modified, or untracked files."))
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                    }
                    .padding(24)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if !hasAnyFiltered {
                    VStack(spacing: 8) {
                        Image(systemName: "line.3.horizontal.decrease.circle")
                            .font(.system(size: 22))
                            .foregroundStyle(.secondary)
                        Text(macWorkspaceReviewText("mac.workspace.filter.empty", "No matching files"))
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(.secondary)
                        Button(macWorkspaceReviewText("mac.workspace.filter.clear", "Clear Filter")) {
                            fileFilter = ""
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                    .padding(24)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 2) {
                            if !staged.isEmpty {
                                changeSection(
                                    title: macWorkspaceReviewText("mac.workspace.section.staged", "Staged Changes"),
                                    count: staged.count,
                                    isExpanded: $stagedSectionExpanded,
                                    actionTitle: macWorkspaceReviewText("mac.workspace.action.unstage_all", "Unstage All"),
                                    actionDisabled: mutationBlocked
                                ) {
                                    runMutation(token) { await unstagePaths(staged) }
                                } content: {
                                    ForEach(staged) { change in
                                        changeRowView(change, snapshot: snapshot)
                                    }
                                }
                            }

                            if !unstaged.isEmpty {
                                changeSection(
                                    title: macWorkspaceReviewText("mac.workspace.section.changes", "Changes"),
                                    count: unstaged.count,
                                    isExpanded: $changesSectionExpanded,
                                    actionTitle: macWorkspaceReviewText("mac.workspace.action.stage_all", "Stage All"),
                                    actionDisabled: mutationBlocked
                                ) {
                                    runMutation(token) { await stagePaths(unstaged.map(\.path)) }
                                } content: {
                                    ForEach(unstaged) { change in
                                        changeRowView(change, snapshot: snapshot)
                                    }
                                }
                            }

                            if !untracked.isEmpty {
                                changeSection(
                                    title: macWorkspaceReviewText("mac.workspace.section.untracked", "Untracked"),
                                    count: untracked.count,
                                    isExpanded: $untrackedSectionExpanded,
                                    actionTitle: macWorkspaceReviewText("mac.workspace.action.stage_all", "Stage All"),
                                    actionDisabled: mutationBlocked
                                ) {
                                    runMutation(token) { await stagePaths(untracked.map(\.path)) }
                                } content: {
                                    ForEach(untracked) { change in
                                        changeRowView(change, snapshot: snapshot)
                                    }
                                }
                            }
                        }
                        .padding(.horizontal, 6)
                        .padding(.vertical, 6)
                    }
                }

                if let feedback {
                    Divider()
                    operationFeedback(feedback)
                }

                if !snapshot.changes.isEmpty {
                    Divider()
                    commitComposer(snapshot)
                }
            } else if isLoading {
                ProgressView(macWorkspaceReviewText("mac.workspace.loading", "Reading workspace…"))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ContentUnavailableView(
                    macWorkspaceReviewText("mac.workspace.no_repository.title", "No Repository"),
                    systemImage: "folder.badge.questionmark",
                    description: Text(errorMessage ?? macWorkspaceReviewText("mac.workspace.no_repository.detail", "Choose a Git workspace from the chat inspector."))
                )
            }
        }
        .background(MacDesignColor.canvas)
    }

    @ViewBuilder
    private func changeSection<Content: View>(
        title: String,
        count: Int,
        isExpanded: Binding<Bool>,
        actionTitle: String,
        actionDisabled: Bool,
        action: @escaping () -> Void,
        @ViewBuilder content: () -> Content
    ) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Button {
                    withAnimation(.easeInOut(duration: 0.14)) {
                        isExpanded.wrappedValue.toggle()
                    }
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: isExpanded.wrappedValue ? "chevron.down" : "chevron.right")
                            .font(.system(size: 9, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 10)
                        Text(title)
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(.secondary)
                        Text(verbatim: "\(count)")
                            .font(.system(size: 10, weight: .semibold, design: .monospaced))
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(Color.primary.opacity(0.06), in: Capsule())
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                Spacer(minLength: 4)

                Button(actionTitle, action: action)
                    .buttonStyle(.plain)
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(actionDisabled ? Color.secondary.opacity(0.5) : MacDesignColor.brand)
                    .disabled(actionDisabled)
            }
            .padding(.horizontal, 6)
            .padding(.top, 6)
            .padding(.bottom, 3)

            if isExpanded.wrappedValue {
                content()
            }
        }
    }

    @ViewBuilder
    private func changeRowView(_ change: MacGitChange, snapshot: MacGitWorkspaceSnapshot) -> some View {
        let token = snapshotToken
        MacGitChangeRow(
            change: change,
            isSelected: selectedChangeID == change.id,
            isBusy: mutationBlocked,
            onSelect: { selectedChangeID = change.id },
            onStageToggle: {
                if change.isStaged {
                    runMutation(token) { await unstagePaths([change]) }
                } else {
                    runMutation(token) { await stageFile(change) }
                }
            },
            onDiscard: { if !mutationBlocked, token == snapshotToken { discardTarget = change } }
        )
        .contextMenu { fileActions(change, snapshot: snapshot) }
    }

    @ViewBuilder
    private var orchestrationBanner: some View {
        let token = snapshotToken
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "person.2.wave.2")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                Text(macWorkspaceReviewText("mac.workspace.orchestration", "Multi-Agent Runs"))
                    .font(.system(size: 11, weight: .semibold))
                Spacer()
                Button {
                    withAnimation(.easeInOut(duration: 0.14)) {
                        showsOrchestrationBanner = false
                    }
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                .help(macWorkspaceReviewText("mac.workspace.dismiss", "Dismiss"))
            }

            ForEach(orchestrationRuns) { run in
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(run.title)
                            .font(.system(size: 11.5, weight: .medium))
                            .lineLimit(1)
                        Spacer()
                        Text(run.status)
                            .font(.system(size: 10, weight: .medium))
                            .foregroundStyle(.secondary)
                    }
                    ForEach(run.work_items) { item in
                        HStack(spacing: 6) {
                            VStack(alignment: .leading, spacing: 1) {
                                Text(item.title)
                                    .font(.system(size: 11))
                                    .lineLimit(1)
                                Text("\(item.backend) · \(item.branch ?? item.status)")
                                    .font(.system(size: 9.5, design: .monospaced))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                            Spacer()
                            if item.status == "ready_to_merge" {
                                Button(macWorkspaceReviewText("mac.workspace.merge", "Merge")) {
                                    runMutation(token) { await runOrchestrationCommand("orchestration_merge", key: "work_id", value: item.id) }
                                }
                                .buttonStyle(.nolaProminent)
                                .controlSize(.mini)
                                .disabled(mutationBlocked)
                                Button(macWorkspaceReviewText("mac.workspace.discard", "Discard")) {
                                    runMutation(token) { await runOrchestrationCommand("orchestration_discard", key: "work_id", value: item.id) }
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.mini)
                                .disabled(mutationBlocked)
                            }
                        }
                    }
                }
                .padding(8)
                .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            }
        }
        .padding(10)
        .background(MacDesignColor.panel.opacity(0.75))
    }

    // MARK: - Right Pane (Modern Diff Viewer)

    @ViewBuilder
    private var rightPane: some View {
        let token = snapshotToken
        Group {
            if let change = selectedChange, let snapshot {
                MacGitDiffDetail(
                    change: change,
                    snapshot: snapshot,
                    rawDiff: diff,
                    hunks: parsedHunks,
                    isLoading: isLoadingDiff,
                    isBusy: mutationBlocked,
                    wrapLines: $wrapDiffLines,
                    onStageToggle: {
                        if change.isStaged {
                            runMutation(token) { await unstagePaths([change]) }
                        } else {
                            runMutation(token) { await stageFile(change) }
                        }
                    },
                    onDiscard: { if !mutationBlocked, token == snapshotToken { discardTarget = change } }
                )
            } else if snapshot?.changes.isEmpty == true {
                ContentUnavailableView(
                    macWorkspaceReviewText("mac.workspace.clean.title", "Workspace Is Clean"),
                    systemImage: "checkmark.circle",
                    description: Text(macWorkspaceReviewText("mac.workspace.clean.detail", "Git reports no staged, modified, or untracked files."))
                )
            } else if snapshot != nil {
                ContentUnavailableView(
                    macWorkspaceReviewText("mac.workspace.review.title", "Review Changes"),
                    systemImage: "doc.text.magnifyingglass",
                    description: Text(macWorkspaceReviewText("mac.workspace.review.detail", "Select a changed file to inspect its diff."))
                )
            } else {
                Color.clear.accessibilityHidden(true)
            }
        }
        .background(MacDesignColor.canvas)
    }

    // MARK: - Commit Composer

    @ViewBuilder
    private func commitComposer(_ snapshot: MacGitWorkspaceSnapshot) -> some View {
        let token = snapshotToken
        let stagedCount = snapshot.stagedChanges.count
        let commitStagedOnly = stagedCount > 0
        let targetCount = commitStagedOnly ? stagedCount : snapshot.uniqueChangedFileCount
        let subjectLength = commitSubject.count
        let counterColor: Color = subjectLength > 72
            ? MacDesignColor.danger
            : (subjectLength > 50 ? MacDesignColor.warning : .secondary)

        VStack(alignment: .leading, spacing: 8) {
            // Subject line with inline char counter + Generate sparkle button
            HStack(spacing: 6) {
                TextField(
                    macWorkspaceReviewText("mac.workspace.commit.placeholder", "Summary (required)"),
                    text: $commitSubject
                )
                .textFieldStyle(.plain)
                .font(.system(size: 12))
                .accessibilityIdentifier("mac-git-commit-summary")
                .onSubmit {
                    if canCommit(snapshot) {
                        runMutation(token) { await performCommit(stagedOnly: commitStagedOnly) }
                    }
                }

                if subjectLength > 0 {
                    Text(verbatim: "\(subjectLength)")
                        .font(.system(size: 10, weight: .medium, design: .monospaced))
                        .monospacedDigit()
                        .foregroundStyle(counterColor)
                }

                Button {
                    Task {
                        guard let token, token == snapshotToken, !mutationBlocked, !isSuggestingCommit else { return }
                        isSuggestingCommit = true
                        defer { isSuggestingCommit = false }
                        let suggestion = await MacWorkspaceGitService.shared.suggestedCommitMessage(
                            for: snapshot,
                            stagedOnly: commitStagedOnly
                        )
                        guard token.isCurrent(
                            generation: snapshotGeneration,
                            activePath: activePath,
                            isCancelled: Task.isCancelled
                        ) else { return }
                        commitSubject = suggestion
                        lastSuggestedCommitMessage = suggestion
                    }
                } label: {
                    if isSuggestingCommit {
                        ProgressView().controlSize(.mini)
                    } else {
                        Image(systemName: "sparkles")
                            .font(.system(size: 11.5, weight: .medium))
                            .foregroundStyle(MacDesignColor.brand)
                    }
                }
                .buttonStyle(.plain)
                .disabled(isSuggestingCommit || mutationBlocked)
                .help(macWorkspaceReviewText("mac.workspace.commit.regenerate", "Generate commit message"))
                .accessibilityLabel(macWorkspaceReviewText("mac.workspace.commit.regenerate", "Generate commit message"))
            }
            .padding(.horizontal, 9)
            .frame(height: 30)
            .background(MacDesignColor.canvas, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .stroke(MacDesignColor.hairline, lineWidth: 1)
            )

            // Optional multi-line description
            TextField(
                macWorkspaceReviewText("mac.workspace.commit.description_placeholder", "Description (optional)"),
                text: $commitDescription,
                axis: .vertical
            )
            .textFieldStyle(.plain)
            .font(.system(size: 11.5))
            .lineLimit(2...4)
            .padding(.horizontal, 9)
            .padding(.vertical, 6)
            .background(MacDesignColor.canvas, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .stroke(MacDesignColor.hairline, lineWidth: 1)
            )
            .accessibilityIdentifier("mac-git-commit-description")

            // Primary Commit CTA (frictionless — no modal dialog!)
            Button {
                runMutation(token) { await performCommit(stagedOnly: commitStagedOnly) }
            } label: {
                HStack(spacing: 6) {
                    if operation == .commit {
                        ProgressView().controlSize(.mini)
                        Text(macWorkspaceReviewText("mac.workspace.commit.creating", "Creating commit…"))
                    } else {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.system(size: 12))
                        Text(
                            commitStagedOnly
                                ? String(
                                    format: macWorkspaceReviewText("mac.workspace.commit.staged_count", "Commit Staged (%lld)"),
                                    Int64(targetCount)
                                )
                                : String(
                                    format: macWorkspaceReviewText("mac.workspace.commit.all_count", "Commit All (%lld)"),
                                    Int64(targetCount)
                                )
                        )
                    }
                }
                .font(.system(size: 12, weight: .semibold))
                .frame(maxWidth: .infinity)
                .frame(height: 28)
            }
            .buttonStyle(.nolaProminent)
            .keyboardShortcut(.return, modifiers: .command)
            .disabled(!canCommit(snapshot))
            .accessibilityIdentifier("mac-git-commit-all")
        }
        .padding(11)
        .background(MacDesignColor.panel)
    }

    // MARK: - Checkpoint & Worktree Controls

    @ViewBuilder
    private var checkpointControls: some View {
        let token = snapshotToken
        HStack(spacing: 4) {
            Button {
                runMutation(token) { await undoCheckpoint() }
            } label: {
                HStack(spacing: 3) {
                    if operation == .undo {
                        ProgressView().controlSize(.mini)
                    } else {
                        Image(systemName: "arrow.uturn.backward")
                            .font(.system(size: 10.5, weight: .semibold))
                    }
                    if undoCount > 0 {
                        Text(verbatim: "\(undoCount)")
                            .font(.system(size: 10, weight: .semibold, design: .monospaced))
                            .monospacedDigit()
                    }
                }
                .padding(.horizontal, 6)
                .frame(height: 22)
                .background(
                    Color.primary.opacity(undoCount > 0 ? 0.08 : 0.03),
                    in: Capsule(style: .continuous)
                )
            }
            .buttonStyle(.plain)
            .disabled(mutationBlocked || undoCount == 0)
            .help(
                undoCount > 0
                    ? String(format: macWorkspaceReviewText("mac.workspace.checkpoint.undo_available", "Undo last turn checkpoint (%lld available)"), Int64(undoCount))
                    : macWorkspaceReviewText("mac.workspace.checkpoint.undo_empty", "No turn checkpoints to undo")
            )
            .accessibilityLabel(macWorkspaceReviewText("mac.workspace.checkpoint.undo_label", "Undo Turn Checkpoint"))
            .accessibilityIdentifier("mac-git-checkpoint-undo")

            Button {
                runMutation(token) { await redoCheckpoint() }
            } label: {
                HStack(spacing: 3) {
                    if operation == .redo {
                        ProgressView().controlSize(.mini)
                    } else {
                        Image(systemName: "arrow.uturn.forward")
                            .font(.system(size: 10.5, weight: .semibold))
                    }
                    if redoCount > 0 {
                        Text(verbatim: "\(redoCount)")
                            .font(.system(size: 10, weight: .semibold, design: .monospaced))
                            .monospacedDigit()
                    }
                }
                .padding(.horizontal, 6)
                .frame(height: 22)
                .background(
                    Color.primary.opacity(redoCount > 0 ? 0.08 : 0.03),
                    in: Capsule(style: .continuous)
                )
            }
            .buttonStyle(.plain)
            .disabled(mutationBlocked || redoCount == 0)
            .help(
                redoCount > 0
                    ? String(format: macWorkspaceReviewText("mac.workspace.checkpoint.redo_available", "Redo turn checkpoint (%lld available)"), Int64(redoCount))
                    : macWorkspaceReviewText("mac.workspace.checkpoint.redo_empty", "No turn checkpoints to redo")
            )
            .accessibilityLabel(macWorkspaceReviewText("mac.workspace.checkpoint.redo_label", "Redo Turn Checkpoint"))
            .accessibilityIdentifier("mac-git-checkpoint-redo")
        }
    }

    @ViewBuilder
    private func worktreeMenu(_ snapshot: MacGitWorkspaceSnapshot) -> some View {
        let token = snapshotToken
        Menu {
            if !worktrees.isEmpty {
                Section(macWorkspaceReviewText("mac.workspace.worktrees.section", "Worktrees")) {
                    ForEach(worktrees) { worktree in
                        Button {
                            guard !mutationBlocked, token == snapshotToken else { return }
                            switchToWorktree(worktree)
                        } label: {
                            let mainSuffix = worktree.isMain
                                ? " · \(macWorkspaceReviewText("mac.workspace.worktrees.main", "Main"))"
                                : ""
                            let folder = worktree.path.lastPathComponent
                            Label(
                                "\(worktree.displayBranch) (\(folder))\(mainSuffix)",
                                systemImage: worktree.isCurrent ? "checkmark" : "arrow.triangle.branch"
                            )
                        }
                        .disabled(mutationBlocked)
                    }
                }
                Divider()
            }
            Button {
                guard !mutationBlocked, token == snapshotToken else { return }
                newWorktreeBranch = ""
                worktreeCreationError = nil
                showsNewWorktreeSheet = true
            } label: {
                Label(
                    macWorkspaceReviewText("mac.workspace.worktrees.new", "New Worktree…"),
                    systemImage: "plus.rectangle.on.folder"
                )
            }
            .disabled(mutationBlocked || !snapshot.hasCommits)
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "arrow.triangle.branch")
                    .font(.system(size: 10.5, weight: .semibold))
                Text(snapshot.branch)
                    .font(.system(size: 11.5, weight: .medium))
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(maxWidth: 170, alignment: .leading)
                if worktrees.count > 1 {
                    Text(verbatim: "· \(worktrees.count)")
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(.secondary)
                }
                Image(systemName: "chevron.down")
                    .font(.system(size: 8, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 8)
            .frame(height: 22)
            .background(Color.primary.opacity(0.06), in: Capsule(style: .continuous))
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .help(macWorkspaceReviewText("mac.workspace.worktrees.help", "Switch Git worktree or create a new isolated worktree"))
        .accessibilityLabel(macWorkspaceReviewText("mac.workspace.worktrees.label", "Git Worktrees"))
        .accessibilityIdentifier("mac-git-worktrees-menu")
    }

    private var newWorktreeSheet: some View {
        let token = snapshotToken
        return VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Image(systemName: "arrow.triangle.branch")
                    .foregroundStyle(MacDesignColor.brand)
                Text(macWorkspaceReviewText("mac.workspace.worktrees.sheet_title", "New Git Worktree"))
                    .font(.headline)
            }
            Text(macWorkspaceReviewText("mac.workspace.worktrees.sheet_detail", "Create an isolated sibling worktree on a new branch and switch the active workspace to it."))
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            TextField(
                macWorkspaceReviewText("mac.workspace.worktrees.branch_placeholder", "Branch name (e.g. feat/refactor-auth)"),
                text: $newWorktreeBranch
            )
            .textFieldStyle(.roundedBorder)
            .accessibilityIdentifier("mac-git-new-worktree-branch")
            .onSubmit {
                if canCreateWorktree { runMutation(token) { await createWorktree() } }
            }
            if let worktreeCreationError {
                Text(worktreeCreationError)
                    .font(.caption)
                    .foregroundStyle(MacDesignColor.danger)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Spacer()
                Button(macWorkspaceReviewText("mac.workspace.cancel", "Cancel"), role: .cancel) {
                    showsNewWorktreeSheet = false
                }
                .keyboardShortcut(.cancelAction)
                .disabled(operation == .createWorktree)
                Button {
                    runMutation(token) { await createWorktree() }
                } label: {
                    if operation == .createWorktree {
                        ProgressView().controlSize(.small)
                    } else {
                        Text(macWorkspaceReviewText("mac.workspace.worktrees.create_switch", "Create & Switch"))
                    }
                }
                .buttonStyle(.nolaProminent)
                .disabled(!canCreateWorktree)
                .accessibilityIdentifier("mac-git-new-worktree-confirm")
            }
        }
        .padding(20)
        .frame(width: 380)
        .background(MacDesignColor.canvas)
    }

    private var canCreateWorktree: Bool {
        !mutationBlocked && !newWorktreeBranch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    // MARK: - Actions & Data Loading

    private var mutationBlocked: Bool {
        isLoading || operation != nil || orchestrationBusyID != nil || snapshot?.requestedURL.path != activePath
            || snapshotToken?.generation != snapshotGeneration || snapshotToken?.path != activePath
    }

    // Capture the version rendered by the control, before its Task is queued.
    private func runMutation(_ token: MacWorkspaceSnapshotToken?, action: @escaping @MainActor () async -> Void) {
        Task { @MainActor in
            guard !Task.isCancelled, !mutationBlocked, token == snapshotToken else { return }
            await action()
        }
    }

    private func refresh() {
        Task {
            guard !mutationBlocked else { return }
            await loadSnapshot()
            await loadOrchestrationRuns()
        }
    }

    private func loadOrchestrationRuns() async {
        let token = snapshotToken
        let client = activityClient
        let loaded: [MacOrchestrationRun] = await Task.detached {
            guard let data = try? JSONSerialization.data(withJSONObject: ["type": "orchestration_list"]),
                  let raw = try? client.executeRawCommand(data),
                  let decoded = try? JSONDecoder().decode(MacOrchestrationListPayload.self, from: raw) else {
                return []
            }
            return decoded.runs
        }.value
        guard token == snapshotToken, !Task.isCancelled else { return }
        orchestrationRuns = loaded
    }

    private func runOrchestrationCommand(_ type: String, key: String, value: String) async {
        orchestrationBusyID = value
        defer { orchestrationBusyID = nil }
        let client = activityClient
        do {
            let data = try JSONSerialization.data(withJSONObject: ["type": type, key: value])
            _ = try await Task.detached {
                try client.executeRawCommand(data)
            }.value
        } catch {
            feedback = MacGitOperationReceipt(
                title: type == "orchestration_discard"
                    ? macWorkspaceReviewText("mac.workspace.discard.failed", "Discard failed")
                    : String(localized: "Failed"),
                detail: error.localizedDescription,
                isError: true
            )
        }
        await loadSnapshot()
        await loadOrchestrationRuns()
    }

    private func loadSnapshot(preferredPath: String? = nil) async {
        snapshotGeneration &+= 1
        let targetURL = activeWorkspaceURL
        let token = MacWorkspaceSnapshotToken(generation: snapshotGeneration, path: targetURL.path)
        let isCurrent: () -> Bool = {
            token.isCurrent(
                generation: snapshotGeneration,
                activePath: activePath,
                isCancelled: Task.isCancelled
            )
        }
        isLoading = true
        errorMessage = nil
        defer {
            if snapshotGeneration == token.generation {
                isLoading = false
            }
        }
        do {
            let value = try await MacWorkspaceGitService.shared.snapshot(at: targetURL)
            guard isCurrent() else { return }
            let previousPath = preferredPath ?? selectedChange?.path
            snapshotToken = token
            snapshot = value
            if let currentID = selectedChangeID, value.changes.contains(where: { $0.id == currentID }) {
                // Keep exact selection
            } else if let previousPath, let sibling = value.changes.first(where: { $0.path == previousPath }) {
                selectedChangeID = sibling.id
            } else {
                selectedChangeID = value.changes.first?.id
            }
            async let loadedWorktrees = (try? await MacWorkspaceGitService.shared.listWorktrees(at: value.repositoryURL)) ?? []
            async let loadedCounts = MacWorkspaceGitService.shared.checkpointCounts(at: value.repositoryURL)
            async let loadedSuggestion = MacWorkspaceGitService.shared.suggestedCommitMessage(
                for: value,
                stagedOnly: !value.stagedChanges.isEmpty
            )
            await loadDiff(force: true)
            guard isCurrent() else { return }
            let resolvedWorktrees = await loadedWorktrees
            guard isCurrent() else { return }
            worktrees = resolvedWorktrees
            let counts = await loadedCounts
            guard isCurrent() else { return }
            undoCount = counts.undo
            redoCount = counts.redo
            let suggestion = await loadedSuggestion
            guard isCurrent() else { return }
            if commitSubject.isEmpty || commitSubject == lastSuggestedCommitMessage {
                commitSubject = suggestion
            }
            lastSuggestedCommitMessage = suggestion
        } catch {
            guard isCurrent() else { return }
            snapshotToken = nil
            snapshot = nil
            worktrees = []
            undoCount = 0
            redoCount = 0
            diff = ""
            parsedHunks = []
            loadedDiffKey = nil
            errorMessage = error.localizedDescription
        }
    }

    private func refreshCheckpointCounts() async {
        let token = MacWorkspaceSnapshotToken(generation: snapshotGeneration, path: activePath)
        let targetURL = snapshot?.repositoryURL ?? activeWorkspaceURL
        let counts = await MacWorkspaceGitService.shared.checkpointCounts(at: targetURL)
        guard token.isCurrent(
            generation: snapshotGeneration,
            activePath: activePath,
            isCancelled: Task.isCancelled
        ) else { return }
        undoCount = counts.undo
        redoCount = counts.redo
    }

    private func stageFile(_ change: MacGitChange) async {
        guard let snapshot else { return }
        operation = .stage
        defer { operation = nil }
        do {
            try await MacWorkspaceGitService.shared.stageFile(path: change.path, in: snapshot.repositoryURL)
            await loadSnapshot(preferredPath: change.path)
        } catch {
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.stage.failed", "Stage failed"),
                detail: error.localizedDescription,
                isError: true
            )
        }
    }

    private func stagePaths(_ paths: [String]) async {
        guard let snapshot, !paths.isEmpty else { return }
        operation = .stage
        defer { operation = nil }
        do {
            try await MacWorkspaceGitService.shared.stageFiles(paths: paths, in: snapshot.repositoryURL)
            await loadSnapshot()
        } catch {
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.stage.failed", "Stage failed"),
                detail: error.localizedDescription,
                isError: true
            )
        }
    }

    private func unstagePaths(_ changes: [MacGitChange]) async {
        guard let snapshot, !changes.isEmpty else { return }
        let paths = changes.flatMap { change -> [String] in
            if change.indexStatus == "R", let original = change.originalPath {
                return [original, change.path]
            }
            return [change.path]
        }
        operation = .unstage
        defer { operation = nil }
        do {
            try await MacWorkspaceGitService.shared.unstageFiles(paths: paths, in: snapshot.repositoryURL)
            await loadSnapshot(preferredPath: changes.count == 1 ? changes.first?.path : nil)
        } catch {
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.unstage.failed", "Unstage failed"),
                detail: error.localizedDescription,
                isError: true
            )
        }
    }

    private func discardFile(_ change: MacGitChange) async {
        guard let snapshot else { return }
        operation = .discard
        defer { operation = nil }
        do {
            try await MacWorkspaceGitService.shared.discardFile(change: change, in: snapshot.repositoryURL)
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.discard.succeeded", "Changes discarded"),
                detail: change.path
            )
            await loadSnapshot()
        } catch {
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.discard.failed", "Discard failed"),
                detail: error.localizedDescription,
                isError: true
            )
        }
    }

    private func canCommit(_ snapshot: MacGitWorkspaceSnapshot) -> Bool {
        !mutationBlocked
            && !snapshot.changes.isEmpty
            && !commitSubject.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func performCommit(stagedOnly: Bool) async {
        guard let snapshot, canCommit(snapshot) else { return }
        operation = .commit
        defer { operation = nil }
        do {
            feedback = try await MacWorkspaceGitService.shared.commit(
                message: commitSubject,
                body: commitDescription,
                stagedOnly: stagedOnly,
                in: snapshot.repositoryURL
            )
            commitSubject = ""
            commitDescription = ""
            lastSuggestedCommitMessage = ""
            await loadSnapshot()
        } catch {
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.commit.failed", "Commit failed"),
                detail: error.localizedDescription,
                isError: true
            )
        }
    }

    private func push() async {
        guard let snapshot else { return }
        operation = .push
        defer { operation = nil }
        do {
            feedback = try await MacWorkspaceGitService.shared.push(snapshot)
            await loadSnapshot()
        } catch {
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.push.failed", "Push failed"),
                detail: error.localizedDescription,
                isError: true
            )
        }
    }

    private func switchToWorktree(_ worktree: MacGitWorktree) {
        let targetPath = worktree.path.standardizedFileURL.path
        guard let snapshot, targetPath != activePath else { return }
        let currentRoot = snapshot.repositoryURL.standardizedFileURL.resolvingSymlinksInPath().path
        commitDrafts[currentRoot] = CommitDraft(
            subject: commitSubject, description: commitDescription, suggestion: lastSuggestedCommitMessage
        )
        let draft = commitDrafts[worktree.id]
        commitSubject = draft?.subject ?? ""
        commitDescription = draft?.description ?? ""
        lastSuggestedCommitMessage = draft?.suggestion ?? ""

        snapshotGeneration &+= 1
        snapshotToken = nil
        self.snapshot = nil
        isLoading = true
        worktrees = []
        orchestrationRuns = []
        undoCount = 0
        redoCount = 0
        selectedChangeID = nil
        diffRequestID = nil
        isLoadingDiff = false
        loadedDiffKey = nil
        diff = ""
        parsedHunks = []
        discardTarget = nil
        showsPushConfirmation = false
        showsNewWorktreeSheet = false
        activePath = targetPath
        NotificationCenter.default.post(
            name: .nolaMacWorkspaceDirectoryDidSwitch,
            object: nil,
            userInfo: ["url": worktree.path]
        )
        feedback = MacGitOperationReceipt(
            title: macWorkspaceReviewText("mac.workspace.worktrees.switched", "Switched worktree"),
            detail: "\(worktree.displayBranch) · \(worktree.path.lastPathComponent)"
        )
    }

    private func createWorktree() async {
        guard canCreateWorktree, let baseURL = snapshot?.repositoryURL else { return }
        operation = .createWorktree
        worktreeCreationError = nil
        defer { operation = nil }
        do {
            let created = try await MacWorkspaceGitService.shared.createWorktree(
                at: baseURL,
                branchName: newWorktreeBranch
            )
            showsNewWorktreeSheet = false
            newWorktreeBranch = ""
            switchToWorktree(created)
        } catch {
            worktreeCreationError = error.localizedDescription
        }
    }

    private func undoCheckpoint() async {
        guard let targetURL = snapshot?.repositoryURL else { return }
        operation = .undo
        defer { operation = nil }
        do {
            let summary = try await MacWorkspaceGitService.shared.undoTurnCheckpoint(at: targetURL)
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.checkpoint.restored", "Checkpoint restored"),
                detail: checkpointSummaryDetail(summary)
            )
            await loadSnapshot()
        } catch {
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.checkpoint.undo_failed", "Undo failed"),
                detail: error.localizedDescription,
                isError: true
            )
        }
    }

    private func redoCheckpoint() async {
        guard let targetURL = snapshot?.repositoryURL else { return }
        operation = .redo
        defer { operation = nil }
        do {
            let summary = try await MacWorkspaceGitService.shared.redoTurnCheckpoint(at: targetURL)
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.checkpoint.reapplied", "Checkpoint reapplied"),
                detail: checkpointSummaryDetail(summary)
            )
            await loadSnapshot()
        } catch {
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.checkpoint.redo_failed", "Redo failed"),
                detail: error.localizedDescription,
                isError: true
            )
        }
    }

    private func checkpointSummaryDetail(_ summary: MacTurnRestoreSummary) -> String {
        var parts: [String] = []
        if !summary.restoredFiles.isEmpty {
            parts.append(
                String(
                    format: macWorkspaceReviewText("mac.workspace.checkpoint.restored_count", "%lld restored"),
                    Int64(summary.restoredFiles.count)
                )
            )
        }
        if !summary.removedFiles.isEmpty {
            parts.append(
                String(
                    format: macWorkspaceReviewText("mac.workspace.checkpoint.removed_count", "%lld removed"),
                    Int64(summary.removedFiles.count)
                )
            )
        }
        if parts.isEmpty {
            return "\(summary.checkpoint.label) · \(macWorkspaceReviewText("mac.workspace.checkpoint.unchanged", "Working tree unchanged"))"
        }
        return "\(summary.checkpoint.label) · \(parts.joined(separator: ", "))"
    }

    private func operationFeedback(_ receipt: MacGitOperationReceipt) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: receipt.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(receipt.isError ? MacDesignColor.warning : MacDesignColor.success)
                .font(.system(size: 12.5, weight: .semibold))
            VStack(alignment: .leading, spacing: 2) {
                Text(receipt.title)
                    .font(.system(size: 11.5, weight: .semibold))
                if !receipt.detail.isEmpty {
                    Text(receipt.detail)
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                        .textSelection(.enabled)
                }
            }
            Spacer(minLength: 6)
            Button {
                feedback = nil
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .semibold))
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .help(macWorkspaceReviewText("mac.workspace.dismiss", "Dismiss"))
            .accessibilityLabel(macWorkspaceReviewText("mac.workspace.dismiss", "Dismiss"))
        }
        .padding(.horizontal, 11)
        .padding(.vertical, 8)
        .background((receipt.isError ? MacDesignColor.warning : MacDesignColor.success).opacity(0.08))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("mac-git-operation-feedback")
    }

    private func publishHelpText(_ snapshot: MacGitWorkspaceSnapshot) -> String {
        if !snapshot.hasCommits {
            return macWorkspaceReviewText("mac.workspace.commit.all", "Commit All Changes")
        }
        if snapshot.upstreamName == nil && !snapshot.hasOriginRemote {
            return macWorkspaceReviewText("mac.workspace.remote.missing", "Add an origin remote before pushing.")
        }
        if snapshot.canPush {
            return macWorkspaceReviewText("mac.workspace.push.help", "Push the current branch")
        }
        return macWorkspaceReviewText("mac.workspace.remote.current", "The remote is up to date.")
    }

    private func loadDiff(force: Bool = true) async {
        guard let snapshot, let change = selectedChange else {
            diffRequestID = nil
            diff = ""
            parsedHunks = []
            loadedDiffKey = nil
            isLoadingDiff = false
            return
        }
        let key = "\(snapshot.repositoryURL.path)::\(change.id)"
        if !force, loadedDiffKey == key, !isLoadingDiff { return }
        let requestID = UUID()
        diffRequestID = requestID
        isLoadingDiff = true
        do {
            let loadedDiff = try await MacWorkspaceGitService.shared.diff(
                for: change,
                staged: change.isStaged,
                in: snapshot
            )
            guard diffRequestID == requestID, selectedChange?.id == change.id else { return }
            diff = loadedDiff
            parsedHunks = MacUnifiedDiffParser.parse(loadedDiff)
            loadedDiffKey = key
            isLoadingDiff = false
        } catch {
            guard diffRequestID == requestID, selectedChange?.id == change.id else { return }
            diff = ""
            parsedHunks = []
            loadedDiffKey = nil
            isLoadingDiff = false
            feedback = MacGitOperationReceipt(
                title: macWorkspaceReviewText("mac.workspace.diff.failed_title", "Unable to load diff"),
                detail: error.localizedDescription,
                isError: true
            )
        }
    }

    @ViewBuilder
    private func fileActions(_ change: MacGitChange, snapshot: MacGitWorkspaceSnapshot) -> some View {
        let token = snapshotToken
        let fileURL = snapshot.repositoryURL.appendingPathComponent(change.path)
        if change.isStaged {
            Button(macWorkspaceReviewText("mac.workspace.action.unstage", "Unstage")) {
                runMutation(token) { await unstagePaths([change]) }
            }
        } else {
            Button(macWorkspaceReviewText("mac.workspace.action.stage", "Stage")) {
                runMutation(token) { await stageFile(change) }
            }
        }
        Button(macWorkspaceReviewText("mac.workspace.discard", "Discard"), role: .destructive) {
            if !mutationBlocked, token == snapshotToken { discardTarget = change }
        }
        Divider()
        Button(macWorkspaceReviewText("mac.workspace.open", "Open")) { NSWorkspace.shared.open(fileURL) }
        Button(macWorkspaceReviewText("mac.workspace.quick_look", "Quick Look")) { MacQuickLookController.shared.preview([fileURL]) }
        Button(macWorkspaceReviewText("mac.workspace.reveal", "Reveal in Finder")) { NSWorkspace.shared.activateFileViewerSelecting([fileURL]) }
        Divider()
        Button(macWorkspaceReviewText("mac.workspace.copy_path", "Copy Relative Path")) {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(change.path, forType: .string)
        }
    }
}

// MARK: - Status Badge

private struct MacGitStatusBadge: View {
    let change: MacGitChange

    var body: some View {
        let color = macGitStatusBadgeColor(for: change)
        Text(change.statusLetter)
            .font(.system(size: 10, weight: .bold, design: .monospaced))
            .foregroundStyle(color)
            .frame(width: 18, height: 18)
            .background(color.opacity(0.14), in: RoundedRectangle(cornerRadius: 4.5, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 4.5, style: .continuous)
                    .stroke(color.opacity(0.28), lineWidth: 0.75)
            )
    }
}

// MARK: - File Row

private struct MacGitChangeRow: View {
    let change: MacGitChange
    let isSelected: Bool
    let isBusy: Bool
    let onSelect: () -> Void
    let onStageToggle: () -> Void
    let onDiscard: () -> Void

    @State private var isHovering = false

    private var fileName: String {
        URL(fileURLWithPath: change.path).lastPathComponent
    }

    private var parentDirectory: String {
        let dir = (change.path as NSString).deletingLastPathComponent
        return dir == "." ? "" : dir
    }

    var body: some View {
        HStack(spacing: 8) {
            MacGitStatusBadge(change: change)

            VStack(alignment: .leading, spacing: 1.5) {
                Text(fileName)
                    .font(.system(size: 12, weight: isSelected ? .semibold : .medium))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if !parentDirectory.isEmpty {
                    Text(parentDirectory)
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.head)
                } else if let originalPath = change.originalPath {
                    Text("← \(URL(fileURLWithPath: originalPath).lastPathComponent)")
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.head)
                }
            }

            Spacer(minLength: 6)

            if isHovering {
                HStack(spacing: 3) {
                    if !change.isStaged {
                        Button(action: onDiscard) {
                            Image(systemName: "arrow.uturn.backward")
                                .font(.system(size: 10, weight: .semibold))
                                .frame(width: 20, height: 20)
                                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 4.5, style: .continuous))
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(.secondary)
                        .disabled(isBusy)
                        .help(macWorkspaceReviewText("mac.workspace.discard", "Discard"))
                    }

                    Button(action: onStageToggle) {
                        Image(systemName: change.isStaged ? "minus" : "plus")
                            .font(.system(size: 10.5, weight: .bold))
                            .frame(width: 20, height: 20)
                            .background(Color.primary.opacity(0.08), in: RoundedRectangle(cornerRadius: 4.5, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(change.isStaged ? MacDesignColor.warning : MacDesignColor.success)
                    .disabled(isBusy)
                    .help(
                        change.isStaged
                            ? macWorkspaceReviewText("mac.workspace.action.unstage", "Unstage")
                            : macWorkspaceReviewText("mac.workspace.action.stage", "Stage")
                    )
                }
            } else {
                lineStatsView
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5.5)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 6.5, style: .continuous)
                .fill(isSelected ? MacDesignColor.selected : (isHovering ? MacDesignColor.hover : .clear))
        )
        .contentShape(Rectangle())
        .onTapGesture(perform: onSelect)
        .onHover { isHovering = $0 }
    }

    @ViewBuilder
    private var lineStatsView: some View {
        if change.isBinary {
            Text(macWorkspaceReviewText("mac.workspace.diff.binary_badge", "BIN"))
                .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                .foregroundStyle(.secondary)
                .padding(.horizontal, 4)
                .padding(.vertical, 1)
                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 3.5))
        } else if change.additions > 0 || change.deletions > 0 {
            HStack(spacing: 4) {
                if change.additions > 0 {
                    Text(verbatim: "+\(change.additions)")
                        .foregroundStyle(MacDesignColor.success)
                }
                if change.deletions > 0 {
                    Text(verbatim: "-\(change.deletions)")
                        .foregroundStyle(MacDesignColor.danger)
                }
            }
            .font(.system(size: 10.5, weight: .medium, design: .monospaced))
            .monospacedDigit()
        }
    }
}

// MARK: - Modern Diff Viewer

private struct MacGitDiffDetail: View {
    let change: MacGitChange
    let snapshot: MacGitWorkspaceSnapshot
    let rawDiff: String
    let hunks: [MacParsedDiffHunk]
    let isLoading: Bool
    let isBusy: Bool
    @Binding var wrapLines: Bool
    let onStageToggle: () -> Void
    let onDiscard: () -> Void

    @State private var copiedFullDiff = false
    @State private var copiedHunkID: Int?

    private var fileURL: URL {
        snapshot.repositoryURL.appendingPathComponent(change.path)
    }

    var body: some View {
        VStack(spacing: 0) {
            stickyHeader
            Divider()

            ZStack {
                if !hunks.isEmpty {
                    diffScrollView
                } else if !isLoading {
                    emptyDiffState
                }

                if isLoading {
                    Rectangle()
                        .fill(.background.opacity(0.84))
                        .overlay {
                            MacLoadingState(macWorkspaceReviewText("mac.workspace.diff.loading", "Loading diff…"))
                        }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(MacDesignColor.canvas)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    private var stickyHeader: some View {
        HStack(spacing: 10) {
            MacGitStatusBadge(change: change)

            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(change.path)
                        .font(.system(size: 12.5, weight: .semibold))
                        .textSelection(.enabled)
                        .lineLimit(1)
                        .truncationMode(.middle)

                    if change.isStaged {
                        Text(macWorkspaceReviewText("mac.workspace.status.staged", "Staged"))
                            .font(.system(size: 9.5, weight: .semibold))
                            .foregroundStyle(MacDesignColor.success)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1.5)
                            .background(MacDesignColor.success.opacity(0.12), in: Capsule())
                    }
                }

                HStack(spacing: 6) {
                    Text(macGitStatusText(change.displayStatus))
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                    if change.isBinary {
                        Text(macWorkspaceReviewText("mac.workspace.diff.binary_file", "Binary file"))
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                    } else if change.additions > 0 || change.deletions > 0 {
                        HStack(spacing: 4) {
                            if change.additions > 0 {
                                Text(verbatim: "+\(change.additions)")
                                    .foregroundStyle(MacDesignColor.success)
                            }
                            if change.deletions > 0 {
                                Text(verbatim: "-\(change.deletions)")
                                    .foregroundStyle(MacDesignColor.danger)
                            }
                        }
                        .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                        .monospacedDigit()
                    }
                }
            }

            Spacer(minLength: 8)

            HStack(spacing: 5) {
                // Wrap toggle
                Button {
                    wrapLines.toggle()
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "text.word.spacing")
                            .font(.system(size: 11))
                        Text(macWorkspaceReviewText("mac.workspace.diff.wrap", "Wrap"))
                            .font(.system(size: 11, weight: .medium))
                    }
                    .padding(.horizontal, 7)
                    .frame(height: 24)
                    .background(
                        wrapLines ? MacDesignColor.brand.opacity(0.14) : Color.primary.opacity(0.05),
                        in: RoundedRectangle(cornerRadius: 5.5, style: .continuous)
                    )
                    .foregroundStyle(wrapLines ? MacDesignColor.brand : .secondary)
                }
                .buttonStyle(.plain)
                .help(macWorkspaceReviewText("mac.workspace.diff.wrap_help", "Toggle soft line wrapping"))

                // Copy full diff
                if !rawDiff.isEmpty {
                    Button {
                        copyText(rawDiff)
                        copiedFullDiff = true
                        Task {
                            try? await Task.sleep(for: .seconds(1.5))
                            copiedFullDiff = false
                        }
                    } label: {
                        Image(systemName: copiedFullDiff ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 11))
                            .frame(width: 24, height: 24)
                            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 5.5, style: .continuous))
                            .foregroundStyle(copiedFullDiff ? MacDesignColor.success : .secondary)
                    }
                    .buttonStyle(.plain)
                    .help(macWorkspaceReviewText("mac.workspace.diff.copy", "Copy Diff"))
                }

                Divider()
                    .frame(height: 15)

                // Stage / Unstage
                Button(action: onStageToggle) {
                    HStack(spacing: 4) {
                        Image(systemName: change.isStaged ? "minus.circle" : "plus.circle")
                            .font(.system(size: 11, weight: .semibold))
                        Text(
                            change.isStaged
                                ? macWorkspaceReviewText("mac.workspace.action.unstage", "Unstage")
                                : macWorkspaceReviewText("mac.workspace.action.stage", "Stage")
                        )
                        .font(.system(size: 11, weight: .medium))
                    }
                    .padding(.horizontal, 8)
                    .frame(height: 24)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5.5, style: .continuous))
                }
                .buttonStyle(.plain)
                .disabled(isBusy)

                // Discard
                Button(action: onDiscard) {
                    Image(systemName: "arrow.uturn.backward")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 24, height: 24)
                        .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 5.5, style: .continuous))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                .disabled(isBusy)
                .help(macWorkspaceReviewText("mac.workspace.discard", "Discard"))

                Divider()
                    .frame(height: 15)

                // Quiet secondary file actions
                Button {
                    NSWorkspace.shared.activateFileViewerSelecting([fileURL])
                } label: {
                    Image(systemName: "folder")
                        .font(.system(size: 11.5))
                }
                .macToolbarIcon()
                .help(macWorkspaceReviewText("mac.workspace.reveal", "Reveal in Finder"))

                Button {
                    NSWorkspace.shared.open(fileURL)
                } label: {
                    Image(systemName: "arrow.up.forward.square")
                        .font(.system(size: 11.5))
                }
                .macToolbarIcon()
                .help(macWorkspaceReviewText("mac.workspace.open", "Open"))
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(MacDesignColor.panel)
    }

    @ViewBuilder
    private var diffScrollView: some View {
        GeometryReader { viewport in
            ScrollView(wrapLines ? [.vertical] : [.horizontal, .vertical]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(hunks) { hunk in
                        MacDiffHunkHeaderBar(
                            hunk: hunk,
                            isCopied: copiedHunkID == hunk.id,
                            onCopy: {
                                copyText(hunk.rawText)
                                copiedHunkID = hunk.id
                                Task {
                                    try? await Task.sleep(for: .seconds(1.5))
                                    if copiedHunkID == hunk.id { copiedHunkID = nil }
                                }
                            }
                        )
                        ForEach(hunk.lines) { line in
                            MacDiffLineRow(line: line, wrapLines: wrapLines)
                        }
                    }
                }
                .padding(.bottom, 20)
                .frame(
                    minWidth: viewport.size.width,
                    maxWidth: wrapLines ? viewport.size.width : nil,
                    alignment: .topLeading
                )
            }
            .defaultScrollAnchor(.topLeading)
        }
    }

    @ViewBuilder
    private var emptyDiffState: some View {
        VStack(spacing: 10) {
            Image(systemName: change.isBinary ? "doc.zipper" : "doc.text")
                .font(.system(size: 28))
                .foregroundStyle(.secondary)
            Text(
                change.isBinary
                    ? macWorkspaceReviewText("mac.workspace.diff.binary_title", "Binary File Changed")
                    : macWorkspaceReviewText("mac.workspace.diff.empty.title", "No Text Diff")
            )
            .font(.system(size: 13.5, weight: .semibold))
            Text(
                change.isBinary
                    ? macWorkspaceReviewText("mac.workspace.diff.binary_detail", "Binary files cannot be displayed as a line-by-line text diff.")
                    : macWorkspaceReviewText("mac.workspace.diff.empty.detail", "This file has no textual changes to display.")
            )
            .font(.system(size: 11.5))
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
            .frame(maxWidth: 320)

            HStack(spacing: 8) {
                Button(macWorkspaceReviewText("mac.workspace.quick_look", "Quick Look")) {
                    MacQuickLookController.shared.preview([fileURL])
                }
                .buttonStyle(.bordered)
                .controlSize(.small)

                Button(macWorkspaceReviewText("mac.workspace.reveal", "Reveal in Finder")) {
                    NSWorkspace.shared.activateFileViewerSelecting([fileURL])
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }
            .padding(.top, 4)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func copyText(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}

private struct MacDiffHunkHeaderBar: View {
    let hunk: MacParsedDiffHunk
    let isCopied: Bool
    let onCopy: () -> Void

    @State private var isHovering = false

    var body: some View {
        HStack(spacing: 8) {
            Text(hunk.rangeHeader)
                .font(.system(size: 11, weight: .semibold, design: .monospaced))
                .foregroundStyle(MacDesignColor.info)
            if !hunk.contextHeader.isEmpty {
                Text(hunk.contextHeader)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            Spacer(minLength: 8)
            if isHovering || isCopied {
                Button(action: onCopy) {
                    HStack(spacing: 3) {
                        Image(systemName: isCopied ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 10))
                        Text(
                            isCopied
                                ? macWorkspaceReviewText("mac.workspace.diff.copied", "Copied")
                                : macWorkspaceReviewText("mac.workspace.diff.copy_hunk", "Copy Hunk")
                        )
                        .font(.system(size: 10, weight: .medium))
                    }
                    .foregroundStyle(isCopied ? MacDesignColor.success : .secondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 4))
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, minHeight: 26, alignment: .leading)
        .background(MacDesignColor.info.opacity(0.08))
        .overlay(alignment: .top) { Divider().opacity(0.6) }
        .overlay(alignment: .bottom) { Divider().opacity(0.6) }
        .onHover { isHovering = $0 }
    }
}

private struct MacDiffLineRow: View {
    let line: MacParsedDiffLine
    let wrapLines: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            // Dual line-number gutters (old | new)
            HStack(spacing: 0) {
                Text(line.oldLineNumber.map(String.init) ?? "")
                    .frame(width: 42, alignment: .trailing)
                    .padding(.trailing, 6)
                Text(line.newLineNumber.map(String.init) ?? "")
                    .frame(width: 42, alignment: .trailing)
                    .padding(.trailing, 8)
            }
            .font(.system(size: 10.5, design: .monospaced))
            .monospacedDigit()
            .foregroundStyle(gutterTextColor)
            .padding(.vertical, 2)
            .background(gutterBackground)

            // Subtle vertical divider between gutter and code
            Rectangle()
                .fill(MacDesignColor.hairline)
                .frame(width: 1)

            // Sign column (+ / - / blank)
            Text(signSymbol)
                .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                .foregroundStyle(signColor)
                .frame(width: 18, alignment: .center)
                .padding(.vertical, 2)

            // Crisp code text
            Text(verbatim: line.text.isEmpty ? " " : line.text)
                .font(.system(size: 12, design: .monospaced))
                .foregroundStyle(line.kind == .meta ? .secondary : .primary)
                .fixedSize(horizontal: !wrapLines, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.trailing, 14)
                .padding(.vertical, 2)
                .textSelection(.enabled)
        }
        .frame(maxWidth: .infinity, minHeight: 20, alignment: .leading)
        .background(rowBackground)
    }

    private var signSymbol: String {
        switch line.kind {
        case .addition: return "+"
        case .deletion: return "-"
        case .context, .meta: return " "
        }
    }

    private var signColor: Color {
        switch line.kind {
        case .addition: return MacDesignColor.success
        case .deletion: return MacDesignColor.danger
        case .context, .meta: return .clear
        }
    }

    private var rowBackground: Color {
        switch line.kind {
        case .addition: return MacDesignColor.success.opacity(0.11)
        case .deletion: return MacDesignColor.danger.opacity(0.11)
        case .meta: return Color.primary.opacity(0.03)
        case .context: return .clear
        }
    }

    private var gutterBackground: Color {
        switch line.kind {
        case .addition: return MacDesignColor.success.opacity(0.16)
        case .deletion: return MacDesignColor.danger.opacity(0.16)
        case .meta: return Color.primary.opacity(0.04)
        case .context: return Color.primary.opacity(0.02)
        }
    }

    private var gutterTextColor: Color {
        switch line.kind {
        case .addition: return MacDesignColor.success.opacity(0.85)
        case .deletion: return MacDesignColor.danger.opacity(0.85)
        case .context, .meta: return .secondary.opacity(0.75)
        }
    }
}

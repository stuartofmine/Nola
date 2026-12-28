// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Reads, reviews, commits, and publishes a native Git workspace.

import Foundation

extension Notification.Name {
    static let nolaMacTurnCheckpointsDidChange = Notification.Name("nola.mac.turnCheckpointsDidChange")
    static let nolaMacWorkspaceDirectoryDidSwitch = Notification.Name("nola.mac.workspaceDirectoryDidSwitch")
}

nonisolated struct MacTurnCheckpoint: Identifiable, Hashable, Sendable {
    let turnId: String
    let timestamp: Date
    let label, treeSHA: String
    let repositoryURL: URL
    var id: String { turnId }
}

nonisolated struct MacTurnRestoreSummary: Equatable, Sendable {
    let checkpoint: MacTurnCheckpoint
    let restoredFiles, removedFiles: [String]
    let remainingUndo, remainingRedo: Int
}

nonisolated struct MacGitWorktree: Identifiable, Hashable, Sendable {
    let path: URL
    let head: String
    let branch: String?
    let isCurrent, isMain: Bool

    var id: String { path.standardizedFileURL.resolvingSymlinksInPath().path }
    var displayBranch: String {
        if let branch, !branch.isEmpty { return branch }
        return head.isEmpty ? "Detached HEAD" : String(head.prefix(7))
    }
}

nonisolated struct MacGitNumStat: Equatable, Hashable, Sendable {
    let additions, deletions: Int
    let isBinary: Bool
}

nonisolated struct MacGitChange: Identifiable, Hashable, Sendable {
    enum Group: String, Sendable {
        case staged, workingTree, untracked

        var title: String {
            switch self {
            case .staged: String(localized: "Staged Changes")
            case .workingTree: String(localized: "Changes")
            case .untracked: String(localized: "Untracked")
            }
        }

        var sortRank: Int {
            switch self {
            case .staged: 0
            case .workingTree: 1
            case .untracked: 2
            }
        }
    }

    let indexStatus, workTreeStatus: Character
    let path: String
    let originalPath: String?
    let isStaged: Bool
    let additions, deletions: Int
    let isBinary: Bool

    init(
        indexStatus: Character, workTreeStatus: Character, path: String,
        originalPath: String? = nil, isStaged: Bool = false,
        additions: Int = 0, deletions: Int = 0, isBinary: Bool = false
    ) {
        self.indexStatus = indexStatus; self.workTreeStatus = workTreeStatus; self.path = path
        self.originalPath = originalPath; self.isStaged = isStaged
        self.additions = additions; self.deletions = deletions; self.isBinary = isBinary
    }

    var id: String { isUntracked ? "untracked:\(path)" : (isStaged ? "staged:\(path)" : "unstaged:\(path)") }
    var isUntracked: Bool { indexStatus == "?" && workTreeStatus == "?" }
    var isConflict: Bool {
        indexStatus == "U" || workTreeStatus == "U"
            || (indexStatus == "A" && workTreeStatus == "A")
            || (indexStatus == "D" && workTreeStatus == "D")
    }
    var group: Group { isUntracked ? .untracked : (isStaged ? .staged : .workingTree) }
    var statusCode: String { String([indexStatus, workTreeStatus]) }
    var activeStatusCharacter: Character { isUntracked ? "?" : (isStaged ? indexStatus : workTreeStatus) }

    var statusLetter: String {
        if isConflict { return "!" }
        if isUntracked { return "U" }
        return switch activeStatusCharacter {
        case "A": "A"
        case "D": "D"
        case "R": "R"
        case "C": "C"
        default: "M"
        }
    }

    var displayStatus: String {
        if isConflict { return String(localized: "Conflict") }
        if isUntracked { return String(localized: "Untracked") }
        return switch activeStatusCharacter {
        case "R": String(localized: "Renamed")
        case "C": String(localized: "Copied")
        case "D": String(localized: "Deleted")
        case "A": String(localized: "Added")
        case "M": String(localized: "Modified")
        default: statusCode.trimmingCharacters(in: .whitespaces)
        }
    }
}

nonisolated struct MacGitWorkspaceSnapshot: Sendable {
    let requestedURL, repositoryURL: URL
    let branch: String
    let changes: [MacGitChange]
    let hasCommits, hasOriginRemote: Bool
    let upstreamName: String?
    let aheadCount, behindCount: Int

    var stagedChanges: [MacGitChange] { changes.filter { $0.group == .staged } }
    var workingTreeChanges: [MacGitChange] { changes.filter { $0.group == .workingTree } }
    var untrackedChanges: [MacGitChange] { changes.filter { $0.group == .untracked } }
    var totalAdditions: Int { changes.reduce(0) { $0 + $1.additions } }
    var totalDeletions: Int { changes.reduce(0) { $0 + $1.deletions } }
    var uniqueChangedFileCount: Int { Set(changes.map(\.path)).count }
    var canPush: Bool {
        guard hasCommits, branch != "Detached HEAD" else { return false }
        return upstreamName == nil ? hasOriginRemote : aheadCount > 0
    }
}

nonisolated struct MacGitOperationReceipt: Sendable {
    let title, detail: String
    let isError: Bool
    init(title: String, detail: String, isError: Bool = false) {
        self.title = title; self.detail = detail; self.isError = isError
    }
}

nonisolated enum MacWorkspaceGitError: LocalizedError {
    case notRepository
    case commandFailed(String)

    var errorDescription: String? {
        switch self {
        case .notRepository: String(localized: "The selected workspace is not a Git repository.")
        case .commandFailed(let message): message
        }
    }
}

actor MacWorkspaceGitService {
    static let shared = MacWorkspaceGitService()

    private struct CheckpointHistory { var undoStack: [MacTurnCheckpoint] = []; var redoStack: [MacTurnCheckpoint] = [] }
    private static let maximumUndoDepth = 50
    private var checkpointHistories: [String: CheckpointHistory] = [:]

    init() {}

    func checkpointCounts(at workspaceURL: URL) async -> (undo: Int, redo: Int) {
        guard let repo = try? await resolveRepositoryURL(at: workspaceURL) else { return (0, 0) }
        let h = checkpointHistories[repositoryKey(for: repo)]
        return (h?.undoStack.count ?? 0, h?.redoStack.count ?? 0)
    }

    func checkpoints(at workspaceURL: URL) async -> (undo: [MacTurnCheckpoint], redo: [MacTurnCheckpoint]) {
        guard let repo = try? await resolveRepositoryURL(at: workspaceURL) else { return ([], []) }
        let h = checkpointHistories[repositoryKey(for: repo)]
        return (h?.undoStack ?? [], h?.redoStack ?? [])
    }

    @discardableResult
    func captureTurnCheckpoint(at workspaceURL: URL, label: String) async throws -> MacTurnCheckpoint {
        let repositoryURL = try await resolveRepositoryURL(at: workspaceURL)
        let treeSHA = try await captureShadowTreeSHA(at: repositoryURL)
        let trimmedLabel = label.trimmingCharacters(in: .whitespacesAndNewlines)
        let checkpoint = MacTurnCheckpoint(
            turnId: UUID().uuidString, timestamp: Date(),
            label: trimmedLabel.isEmpty ? "Turn" : trimmedLabel, treeSHA: treeSHA, repositoryURL: repositoryURL
        )
        let key = repositoryKey(for: repositoryURL)
        var history = checkpointHistories[key] ?? CheckpointHistory()
        history.undoStack.append(checkpoint)
        if history.undoStack.count > Self.maximumUndoDepth {
            history.undoStack.removeFirst(history.undoStack.count - Self.maximumUndoDepth)
        }
        history.redoStack.removeAll()
        checkpointHistories[key] = history
        postCheckpointsChanged(repositoryURL: repositoryURL)
        return checkpoint
    }

    func undoTurnCheckpoint(at workspaceURL: URL) async throws -> MacTurnRestoreSummary {
        try await applyTurnCheckpoint(at: workspaceURL, isUndo: true)
    }

    func redoTurnCheckpoint(at workspaceURL: URL) async throws -> MacTurnRestoreSummary {
        try await applyTurnCheckpoint(at: workspaceURL, isUndo: false)
    }

    private func applyTurnCheckpoint(at workspaceURL: URL, isUndo: Bool) async throws -> MacTurnRestoreSummary {
        let repositoryURL = try await resolveRepositoryURL(at: workspaceURL)
        let key = repositoryKey(for: repositoryURL)
        guard var history = checkpointHistories[key],
              let target = isUndo ? history.undoStack.last : history.redoStack.last else {
            throw MacWorkspaceGitError.commandFailed(
                isUndo ? "No turn checkpoint available to undo." : "No turn checkpoint available to redo."
            )
        }
        let currentTreeSHA = try await captureShadowTreeSHA(at: repositoryURL)
        let applied = try await applyShadowTree(from: currentTreeSHA, to: target.treeSHA, at: repositoryURL)
        let displaced = MacTurnCheckpoint(
            turnId: target.turnId, timestamp: Date(), label: target.label,
            treeSHA: currentTreeSHA, repositoryURL: repositoryURL
        )
        if isUndo { history.undoStack.removeLast(); history.redoStack.append(displaced) }
        else { history.redoStack.removeLast(); history.undoStack.append(displaced) }
        checkpointHistories[key] = history
        postCheckpointsChanged(repositoryURL: repositoryURL)
        return MacTurnRestoreSummary(
            checkpoint: target, restoredFiles: applied.restored, removedFiles: applied.removed,
            remainingUndo: history.undoStack.count, remainingRedo: history.redoStack.count
        )
    }

    func listWorktrees(at workspaceURL: URL) async throws -> [MacGitWorktree] {
        let repositoryURL = try await resolveRepositoryURL(at: workspaceURL)
        return Self.parseWorktrees(try await runGit(["worktree", "list", "--porcelain"], at: repositoryURL), currentRepositoryURL: repositoryURL)
    }

    func createWorktree(at workspaceURL: URL, branchName: String) async throws -> MacGitWorktree {
        let repositoryURL = try await resolveRepositoryURL(at: workspaceURL)
        let validated = try Self.validatedBranchName(branchName)
        do { _ = try await runGit(["check-ref-format", "--branch", validated], at: repositoryURL) }
        catch { throw MacWorkspaceGitError.commandFailed("Invalid branch name: \(validated)") }
        let parentURL = repositoryURL.deletingLastPathComponent()
        let folderName = Self.worktreeDirectoryName(repositoryName: repositoryURL.lastPathComponent, branchName: validated)
        let targetURL = parentURL.appendingPathComponent(folderName, isDirectory: true).standardizedFileURL
        guard targetURL.deletingLastPathComponent().standardizedFileURL == parentURL.standardizedFileURL else {
            throw MacWorkspaceGitError.commandFailed("Invalid worktree target path.")
        }
        guard !FileManager.default.fileExists(atPath: targetURL.path) else {
            throw MacWorkspaceGitError.commandFailed("A directory already exists at \(folderName).")
        }
        _ = try await runGit(["worktree", "add", "-b", validated, targetURL.path], at: repositoryURL)
        let worktrees = try await listWorktrees(at: targetURL)
        let targetKey = repositoryKey(for: targetURL)
        if let created = worktrees.first(where: { repositoryKey(for: $0.path) == targetKey }) { return created }
        let head = (try? await runGit(["rev-parse", "HEAD"], at: targetURL))?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return MacGitWorktree(path: targetURL, head: head, branch: validated, isCurrent: true, isMain: false)
    }

    func removeWorktree(_ worktree: MacGitWorktree, at workspaceURL: URL) async throws {
        guard !worktree.isMain, !worktree.isCurrent else {
            throw MacWorkspaceGitError.commandFailed("Cannot remove the main or active worktree.")
        }
        let repositoryURL = try await resolveRepositoryURL(at: workspaceURL)
        _ = try await runGit(["worktree", "remove", worktree.path.path], at: repositoryURL)
    }

    nonisolated static func parseWorktrees(_ output: String, currentRepositoryURL: URL) -> [MacGitWorktree] {
        let normalizedCurrent = currentRepositoryURL.standardizedFileURL.resolvingSymlinksInPath().path
        var results: [MacGitWorktree] = []
        var currentPath: String?
        var currentHead = ""
        var currentBranch: String?

        func flush() {
            guard let path = currentPath, !path.isEmpty else { return }
            let url = URL(fileURLWithPath: path, isDirectory: true)
            let normalized = url.standardizedFileURL.resolvingSymlinksInPath().path
            results.append(MacGitWorktree(path: url, head: currentHead, branch: currentBranch, isCurrent: normalized == normalizedCurrent, isMain: results.isEmpty))
            currentPath = nil; currentHead = ""; currentBranch = nil
        }

        for rawLine in output.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let line = String(rawLine)
            if line.isEmpty { flush() }
            else if let path = line.strippingPrefix("worktree ") { flush(); currentPath = path }
            else if let head = line.strippingPrefix("HEAD ") { currentHead = head }
            else if let ref = line.strippingPrefix("branch ") { currentBranch = ref.strippingPrefix("refs/heads/") ?? ref }
            else if line == "detached" { currentBranch = nil }
        }
        flush()
        return results
    }

    nonisolated static func parseDiffTreeNameStatus(_ data: Data) -> (restored: [String], removed: [String]) {
        let fields = data.split(separator: 0, omittingEmptySubsequences: true).map { String(decoding: Data($0), as: UTF8.self) }
        var restored: [String] = [], removed: [String] = []
        var index = 0
        while index + 1 < fields.count {
            let status = fields[index], path = fields[index + 1]
            if status.hasPrefix("D") { removed.append(path) }
            else if !path.isEmpty { restored.append(path) }
            index += 2
        }
        return (restored.sorted(), removed.sorted())
    }

    nonisolated static func validatedBranchName(_ raw: String) throws -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw MacWorkspaceGitError.commandFailed("Enter a branch name.") }
        guard !trimmed.hasPrefix("-"), !trimmed.hasPrefix("."), !trimmed.hasPrefix("/"),
              !trimmed.hasSuffix("."), !trimmed.hasSuffix("/"), !trimmed.hasSuffix(".lock"),
              !trimmed.contains(".."), !trimmed.contains("//"), !trimmed.contains("@{"), trimmed != "@",
              trimmed.rangeOfCharacter(from: CharacterSet.whitespacesAndNewlines.union(.controlCharacters).union(CharacterSet(charactersIn: "~^:?*[\\"))) == nil else {
            throw MacWorkspaceGitError.commandFailed("Invalid branch name: \(trimmed)")
        }
        return trimmed
    }

    nonisolated static func worktreeDirectoryName(repositoryName: String, branchName: String) -> String {
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "._-"))
        var sanitized = "", previousDash = false
        for scalar in branchName.unicodeScalars {
            if allowed.contains(scalar) { sanitized.unicodeScalars.append(scalar); previousDash = false }
            else if !previousDash { sanitized.append("-"); previousDash = true }
        }
        let trimmed = sanitized.trimmingCharacters(in: CharacterSet(charactersIn: "-."))
        return "\(repositoryName)-\(trimmed.isEmpty ? "worktree" : trimmed)"
    }

    private func resolveRepositoryURL(at workspaceURL: URL) async throws -> URL {
        let rootOutput: String
        do { rootOutput = try await runGit(["rev-parse", "--show-toplevel"], at: workspaceURL) }
        catch { throw MacWorkspaceGitError.notRepository }
        let rootPath = rootOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rootPath.isEmpty else { throw MacWorkspaceGitError.notRepository }
        return URL(fileURLWithPath: rootPath, isDirectory: true)
    }

    private func repositoryKey(for url: URL) -> String { url.standardizedFileURL.resolvingSymlinksInPath().path }

    private func withShadowIndex<T>(prefix: String, body: ([String: String]) async throws -> T) async throws -> T {
        let shadowDir = FileManager.default.temporaryDirectory.appendingPathComponent("\(prefix)-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: shadowDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: shadowDir) }
        return try await body(["GIT_INDEX_FILE": shadowDir.appendingPathComponent("index").path])
    }

    private func runGitBatched(_ prefixArgs: [String], paths: [String], at repositoryURL: URL, extraEnvironment: [String: String] = [:]) async throws {
        for offset in stride(from: 0, to: paths.count, by: 100) {
            let batch = Array(paths[offset..<min(offset + 100, paths.count)])
            _ = try await runGit(prefixArgs + batch, at: repositoryURL, extraEnvironment: extraEnvironment)
        }
    }

    private func captureShadowTreeSHA(at repositoryURL: URL) async throws -> String {
        try await withShadowIndex(prefix: "nola-git-shadow") { env in
            _ = try await runGit(["add", "-A"], at: repositoryURL, extraEnvironment: env)
            let sha = try await runGit(["write-tree"], at: repositoryURL, extraEnvironment: env).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !sha.isEmpty else { throw MacWorkspaceGitError.commandFailed("Failed to write Git shadow tree.") }
            return sha
        }
    }

    private func applyShadowTree(from fromTreeSHA: String, to toTreeSHA: String, at repositoryURL: URL) async throws -> (restored: [String], removed: [String]) {
        guard fromTreeSHA != toTreeSHA else { return ([], []) }
        let diffData = try await runGitData(["diff-tree", "-r", "--name-status", "--no-renames", "-z", fromTreeSHA, toTreeSHA], at: repositoryURL)
        let plan = Self.parseDiffTreeNameStatus(diffData)
        let fm = FileManager.default
        let canonicalRoot = repositoryURL.standardizedFileURL.resolvingSymlinksInPath()
        for relativePath in plan.removed {
            let fileURL = canonicalRoot.appendingPathComponent(relativePath).standardizedFileURL
            guard MacAppEnvironment.contains(fileURL, in: canonicalRoot), fileURL.path != canonicalRoot.path else { continue }
            if fm.fileExists(atPath: fileURL.path) { try fm.removeItem(at: fileURL) }
            var parent = fileURL.deletingLastPathComponent().standardizedFileURL
            while parent.path != canonicalRoot.path && MacAppEnvironment.contains(parent, in: canonicalRoot) {
                guard ((try? fm.contentsOfDirectory(atPath: parent.path)) ?? []).isEmpty else { break }
                try? fm.removeItem(at: parent)
                parent = parent.deletingLastPathComponent().standardizedFileURL
            }
        }
        if !plan.restored.isEmpty {
            try await withShadowIndex(prefix: "nola-git-restore") { env in
                try await runGitBatched(["checkout", toTreeSHA, "--"], paths: plan.restored, at: repositoryURL, extraEnvironment: env)
            }
        }
        return plan
    }

    private func postCheckpointsChanged(repositoryURL: URL) {
        let path = repositoryKey(for: repositoryURL)
        Task { @MainActor in
            NotificationCenter.default.post(name: .nolaMacTurnCheckpointsDidChange, object: nil, userInfo: ["repositoryPath": path])
        }
    }

    func snapshot(at workspaceURL: URL, allowEnclosingRepository: Bool = true) async throws -> MacGitWorkspaceSnapshot {
        let repo = try await resolveRepositoryURL(at: workspaceURL)
        guard allowEnclosingRepository || MacAppEnvironment.contains(repo, in: workspaceURL) else { throw MacWorkspaceGitError.notRepository }
        let branch = (try? await runGit(["branch", "--show-current"], at: repo))?.trimmingCharacters(in: .whitespacesAndNewlines)
        async let statusDataTask = runGitData(["status", "--porcelain=v1", "-z", "--untracked-files=all"], at: repo)
        async let unstagedTask = try? runGitData(["diff", "--numstat", "-z"], at: repo)
        async let stagedTask = try? runGitData(["diff", "--cached", "--numstat", "-z"], at: repo)
        let statusData = try await statusDataTask
        let unstagedStats = (await unstagedTask).map(Self.parseNumStat) ?? [:], stagedStats = (await stagedTask).map(Self.parseNumStat) ?? [:]
        let hasCommits = (try? await runGit(["rev-parse", "--verify", "HEAD"], at: repo)) != nil
        let remotes = (try? await runGit(["remote"], at: repo))?.split(whereSeparator: \.isNewline).map(String.init) ?? []
        let upstream = (try? await runGit(["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"], at: repo))?.trimmingCharacters(in: .whitespacesAndNewlines)
        let div = await divergenceCounts(at: repo, hasUpstream: upstream?.isEmpty == false)
        return MacGitWorkspaceSnapshot(
            requestedURL: workspaceURL, repositoryURL: repo, branch: branch?.isEmpty == false ? branch! : "Detached HEAD",
            changes: parseStatus(statusData, stagedStats: stagedStats, unstagedStats: unstagedStats, repositoryURL: repo),
            hasCommits: hasCommits, hasOriginRemote: remotes.contains("origin"),
            upstreamName: upstream?.isEmpty == false ? upstream : nil, aheadCount: div.ahead, behindCount: div.behind
        )
    }

    func diff(for change: MacGitChange, in snapshot: MacGitWorkspaceSnapshot) async throws -> String {
        try await diff(for: change, staged: change.isStaged, in: snapshot)
    }

    func diff(for change: MacGitChange, staged: Bool, in snapshot: MacGitWorkspaceSnapshot) async throws -> String {
        if change.isUntracked { return try previewUntrackedFile(snapshot.repositoryURL.appendingPathComponent(change.path)) }
        let args = staged
            ? ["diff", "--cached", "--no-ext-diff", "--no-color", "--", change.path]
            : ["diff", "--no-ext-diff", "--no-color", "--", change.path]
        return try await runGit(args, at: snapshot.repositoryURL, maximumBytes: 800_000)
    }

    func stageFile(path: String, in workspaceRoot: URL) async throws {
        let repo = try await resolveRepositoryURL(at: workspaceRoot)
        _ = try await runGit(["--literal-pathspecs", "add", "--", path], at: repo)
    }

    func stageFiles(paths: [String], in workspaceRoot: URL) async throws {
        guard !paths.isEmpty else { return }
        try await runGitBatched(["--literal-pathspecs", "add", "--"], paths: paths, at: try await resolveRepositoryURL(at: workspaceRoot))
    }

    func unstageFile(path: String, in workspaceRoot: URL) async throws {
        try await unstageFiles(paths: [path], in: workspaceRoot)
    }

    func unstageFiles(paths: [String], in workspaceRoot: URL) async throws {
        guard !paths.isEmpty else { return }
        try await runGitBatched(["--literal-pathspecs", "reset", "--"], paths: paths, at: try await resolveRepositoryURL(at: workspaceRoot))
    }

    func discardFile(change: MacGitChange, in workspaceRoot: URL) async throws {
        let repositoryURL = try await resolveRepositoryURL(at: workspaceRoot)
        if change.isUntracked { try removeUntrackedFile(relativePath: change.path, in: repositoryURL); return }
        if change.isStaged {
            do { _ = try await runGit(["restore", "--staged", "--worktree", "--", change.path], at: repositoryURL) }
            catch {
                try await unstageFile(path: change.path, in: repositoryURL)
                if change.indexStatus == "A" { try removeUntrackedFile(relativePath: change.path, in: repositoryURL) }
                else { _ = try await runGit(["checkout", "HEAD", "--", change.path], at: repositoryURL) }
            }
            return
        }
        do { _ = try await runGit(["restore", "--", change.path], at: repositoryURL) }
        catch { _ = try await runGit(["checkout", "--", change.path], at: repositoryURL) }
    }

    func commit(message: String, body: String = "", stagedOnly: Bool, in workspaceRoot: URL) async throws -> MacGitOperationReceipt {
        let subject = message.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !subject.isEmpty else { throw MacWorkspaceGitError.commandFailed(String(localized: "Enter a commit message first.")) }
        let repositoryURL = try await resolveRepositoryURL(at: workspaceRoot)
        if !stagedOnly { _ = try await runGit(["add", "--all", "--", "."], at: repositoryURL) }
        var args = ["commit", "-m", subject]
        let trimmedBody = body.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedBody.isEmpty { args.append(contentsOf: ["-m", trimmedBody]) }
        let output = try await runGit(args, at: repositoryURL).trimmingCharacters(in: .whitespacesAndNewlines)
        return MacGitOperationReceipt(title: String(localized: "Changes committed"), detail: output)
    }

    func suggestedCommitMessage(for snapshot: MacGitWorkspaceSnapshot, stagedOnly: Bool = false) -> String {
        let staged = snapshot.stagedChanges
        let changes = (stagedOnly && !staged.isEmpty) ? staged : snapshot.changes
        guard !changes.isEmpty else { return "" }
        let paths = changes.map(\.path)
        let extensions = paths.map { URL(fileURLWithPath: $0).pathExtension.lowercased() }
        let testPaths = paths.filter(isTestPath)
        let implPaths = paths.filter { !isTestPath($0) }
        let subject = commitSubject(paths: implPaths.isEmpty ? paths : implPaths, totalChangeCount: changes.count)
        let summary = !testPaths.isEmpty && !implPaths.isEmpty ? "\(subject) + \(String(localized: "test coverage"))" : subject
        if changes.allSatisfy(\.isUntracked) { return "feat: \(String.localizedStringWithFormat(String(localized: "add %@"), summary))" }
        if changes.allSatisfy({ $0.indexStatus == "D" || $0.workTreeStatus == "D" }) { return "chore: \(String.localizedStringWithFormat(String(localized: "remove %@"), summary))" }
        if testPaths.count == paths.count { return "test: \(String.localizedStringWithFormat(String(localized: "update %@"), subject))" }
        if extensions.allSatisfy({ ["md", "mdx", "txt", "rst"].contains($0) }) { return "docs: \(String.localizedStringWithFormat(String(localized: "update %@"), subject))" }
        return "chore: \(String.localizedStringWithFormat(String(localized: "update %@"), testPaths.isEmpty ? subject : summary))"
    }

    private func isTestPath(_ path: String) -> Bool {
        let l = path.lowercased()
        return l.contains("/test") || l.contains("tests/") || l.hasSuffix("tests.swift") || l.hasSuffix("_test.py") || l.hasSuffix(".test.ts") || l.hasSuffix(".spec.ts")
    }

    private func commitSubject(paths: [String], totalChangeCount: Int) -> String {
        guard totalChangeCount > 1 else {
            return paths.first.map { URL(fileURLWithPath: $0).lastPathComponent }
                ?? String.localizedStringWithFormat(String(localized: "%lld workspace files"), Int64(totalChangeCount))
        }
        let labels = Array(Set(paths.compactMap(topLevelLabel))).sorted()
        if labels.count == 1, let label = labels.first { return label }
        if labels.count == 2 { return labels.joined(separator: " and ") }
        return String.localizedStringWithFormat(String(localized: "%lld workspace files"), Int64(totalChangeCount))
    }

    private func topLevelLabel(_ path: String) -> String? {
        let parts = path.split(separator: "/")
        guard let first = parts.first else { return nil }
        let comp = first.lowercased() == "apps" && parts.count > 1 ? String(parts[1]) : String(first)
        return switch comp.lowercased() {
        case "macos", "nolamac": "Mac"
        case "ios", "nola": "iOS"
        case "windows": "Windows"
        case "android": "Android"
        case "cli": "CLI"
        case "web": "Web"
        case "core": "Core"
        case "backend": "Backend"
        default: comp
        }
    }

    func push(_ snapshot: MacGitWorkspaceSnapshot) async throws -> MacGitOperationReceipt {
        let branch = snapshot.branch.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !branch.isEmpty, branch != "Detached HEAD" else {
            throw MacWorkspaceGitError.commandFailed(String(localized: "Check out a branch before pushing."))
        }
        let args: [String]
        if snapshot.upstreamName != nil { args = ["push"] }
        else {
            guard snapshot.hasOriginRemote else {
                throw MacWorkspaceGitError.commandFailed(String(localized: "Add an origin remote before pushing."))
            }
            args = ["push", "--set-upstream", "origin", branch]
        }
        let output = try await runGit(args, at: snapshot.repositoryURL).trimmingCharacters(in: .whitespacesAndNewlines)
        return MacGitOperationReceipt(title: String(localized: "Push completed"), detail: output.isEmpty ? String(localized: "The remote is up to date.") : output)
    }

    private func divergenceCounts(at repositoryURL: URL, hasUpstream: Bool) async -> (ahead: Int, behind: Int) {
        guard hasUpstream, let output = try? await runGit(["rev-list", "--left-right", "--count", "HEAD...@{upstream}"], at: repositoryURL) else { return (0, 0) }
        let values = output.split(whereSeparator: \.isWhitespace).compactMap { Int($0) }
        return values.count == 2 ? (values[0], values[1]) : (0, 0)
    }

    nonisolated static func parseNumStat(_ data: Data) -> [String: MacGitNumStat] {
        let tokens = data.split(separator: 0, omittingEmptySubsequences: false).map { String(decoding: Data($0), as: UTF8.self) }
        var results: [String: MacGitNumStat] = [:]
        var index = 0
        while index < tokens.count {
            let token = tokens[index]
            let parts = token.split(separator: "\t", maxSplits: 2, omittingEmptySubsequences: false)
            guard !token.isEmpty, parts.count == 3 else { index += 1; continue }
            let addPart = String(parts[0]), delPart = String(parts[1]), pathPart = String(parts[2])
            let stat = MacGitNumStat(additions: Int(addPart) ?? 0, deletions: Int(delPart) ?? 0, isBinary: addPart == "-" && delPart == "-")
            if pathPart.isEmpty {
                guard index + 2 < tokens.count else { break }
                let newPath = tokens[index + 2]
                if !newPath.isEmpty { results[newPath] = stat }
                index += 3
            } else {
                results[pathPart] = stat
                index += 1
            }
        }
        return results
    }

    private func parseStatus(
        _ data: Data, stagedStats: [String: MacGitNumStat],
        unstagedStats: [String: MacGitNumStat], repositoryURL: URL
    ) -> [MacGitChange] {
        let records = data.split(separator: 0, omittingEmptySubsequences: true).map { Data($0) }
        var output: [MacGitChange] = []
        var index = 0
        while index < records.count {
            let record = String(decoding: records[index], as: UTF8.self)
            guard record.count >= 3 else { index += 1; continue }
            let chars = Array(record)
            let idx = chars[0], wt = chars[1], path = String(chars.dropFirst(3))
            var originalPath: String?
            if (idx == "R" || idx == "C" || wt == "R" || wt == "C") && index + 1 < records.count {
                index += 1
                originalPath = String(decoding: records[index], as: UTF8.self)
            }
            func appendChange(_ i: Character, _ w: Character, orig: String? = nil, staged: Bool, stat: MacGitNumStat?) {
                output.append(MacGitChange(
                    indexStatus: i, workTreeStatus: w, path: path, originalPath: orig, isStaged: staged,
                    additions: stat?.additions ?? 0, deletions: stat?.deletions ?? 0, isBinary: stat?.isBinary ?? false
                ))
            }
            if idx == "?" && wt == "?" {
                appendChange("?", "?", staged: false, stat: untrackedFileStats(at: repositoryURL.appendingPathComponent(path)))
            } else if idx == "U" || wt == "U" || (idx == "A" && wt == "A") || (idx == "D" && wt == "D") {
                appendChange(idx, wt, orig: originalPath, staged: false, stat: unstagedStats[path] ?? stagedStats[path])
            } else {
                if idx != " " { appendChange(idx, " ", orig: originalPath, staged: true, stat: stagedStats[path]) }
                if wt != " " { appendChange(" ", wt, staged: false, stat: unstagedStats[path]) }
            }
            index += 1
        }
        return output.sorted {
            $0.group != $1.group ? $0.group.sortRank < $1.group.sortRank : $0.path.localizedCaseInsensitiveCompare($1.path) == .orderedAscending
        }
    }

    private func removeUntrackedFile(relativePath: String, in repositoryURL: URL) throws {
        let canonicalRoot = repositoryURL.standardizedFileURL.resolvingSymlinksInPath()
        let fileURL = canonicalRoot.appendingPathComponent(relativePath).standardizedFileURL
        guard MacAppEnvironment.contains(fileURL, in: canonicalRoot), fileURL.path != canonicalRoot.path,
              MacAppEnvironment.contains(fileURL.deletingLastPathComponent().resolvingSymlinksInPath(), in: canonicalRoot) else {
            throw MacWorkspaceGitError.commandFailed(String(localized: "Refused to remove a file outside the workspace."))
        }
        if FileManager.default.fileExists(atPath: fileURL.path) { try FileManager.default.removeItem(at: fileURL) }
    }

    private func readUntrackedTextLines(at url: URL) throws -> (lines: [Substring], isBinary: Bool) {
        guard let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
              values.isRegularFile == true, values.isSymbolicLink != true else { return ([], false) }
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let data = try handle.read(upToCount: 500_000) ?? Data()
        guard !data.isEmpty else { return ([], false) }
        if data.contains(0) { return ([], true) }
        var lines = String(decoding: data, as: UTF8.self).split(separator: "\n", omittingEmptySubsequences: false)
        if lines.last?.isEmpty == true { lines.removeLast() }
        return (lines, false)
    }

    private func untrackedFileStats(at url: URL) -> MacGitNumStat {
        guard let r = try? readUntrackedTextLines(at: url) else { return MacGitNumStat(additions: 0, deletions: 0, isBinary: false) }
        return MacGitNumStat(additions: r.lines.count, deletions: 0, isBinary: r.isBinary)
    }

    private func previewUntrackedFile(_ url: URL, maxLines: Int = 500) throws -> String {
        let r = try readUntrackedTextLines(at: url)
        guard !r.isBinary, !r.lines.isEmpty else { return "" }
        let clipped = r.lines.prefix(maxLines)
        let suffix = r.lines.count > maxLines ? " (\(clipped.count)/\(r.lines.count))" : ""
        return (["@@ -0,0 +1,\(clipped.count) @@\(suffix)"] + clipped.map { "+\($0)" }).joined(separator: "\n")
    }

    private func runGit(_ arguments: [String], at directory: URL, extraEnvironment: [String: String] = [:], maximumBytes: Int = 200_000) async throws -> String {
        String(decoding: try await runGitData(arguments, at: directory, extraEnvironment: extraEnvironment, maximumBytes: maximumBytes), as: UTF8.self)
    }

    private func runGitData(_ arguments: [String], at directory: URL, extraEnvironment: [String: String] = [:], maximumBytes: Int = 2_000_000) async throws -> Data {
        let process = Process(), outputPipe = Pipe(), errorPipe = Pipe()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        process.arguments = ["-c", "core.quotepath=false"] + arguments
        process.currentDirectoryURL = directory
        if !extraEnvironment.isEmpty {
            var env = ProcessInfo.processInfo.environment
            for (k, v) in extraEnvironment { env[k] = v }
            process.environment = env
        }
        process.standardOutput = outputPipe; process.standardError = errorPipe; process.standardInput = FileHandle.nullDevice
        let status: Int32 = try await withCheckedThrowingContinuation { continuation in
            process.terminationHandler = { finished in
                continuation.resume(returning: finished.terminationStatus)
            }
            do {
                try process.run()
            } catch {
                process.terminationHandler = nil
                continuation.resume(throwing: error)
            }
        }
        let output = try await Task.detached { try outputPipe.fileHandleForReading.readToEnd() ?? Data() }.value
        let error = try await Task.detached { try errorPipe.fileHandleForReading.readToEnd() ?? Data() }.value
        guard status == 0 else {
            let msg = String(decoding: error.prefix(4_000), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw MacWorkspaceGitError.commandFailed(msg.isEmpty ? "Git exited with status \(status)." : msg)
        }
        return output.count > maximumBytes ? output.prefix(maximumBytes) : output
    }
}

private extension String {
    nonisolated func strippingPrefix(_ prefix: String) -> String? {
        hasPrefix(prefix) ? String(dropFirst(prefix.count)) : nil
    }
}

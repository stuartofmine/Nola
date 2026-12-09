// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Chooses calm, stage-oriented localized headings and phase summaries for assistant activity UI.

import Foundation

nonisolated enum MacExecutionStage: String, CaseIterable, Hashable, Sendable {
    case reading
    case searching
    case editing
    case git
    case running
    case webSearch = "web_search"
    case memory
    case delegating
    case compacting
    case analyzing
    case working

    /// Classifies an explicit structured stage identifier emitted by Rust Core.
    /// Never matches user prompt text.
    static func from(stageName: String?) -> MacExecutionStage? {
        guard let raw = stageName?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        let normalized = raw
            .lowercased()
            .replacingOccurrences(of: "-", with: "_")
            .replacingOccurrences(of: " ", with: "_")
            .replacingOccurrences(of: ".", with: "_")
        switch normalized {
        case "reading", "file_read", "inspecting", "view", "outline", "lsp":
            return .reading
        case "searching", "exploring", "explore", "code_search", "grep", "glob", "find":
            return .searching
        case "editing", "edit", "writing", "patching", "modifying", "file_write", "file_edit":
            return .editing
        case "git", "diff", "commit", "git_status", "git_diff":
            return .git
        case "running", "run", "command", "shell", "executing", "testing", "building", "verifying":
            return .running
        case "web_search", "web", "browsing", "fetching", "browser", "search_web":
            return .webSearch
        case "memory", "recall", "knowledge", "context", "consulting_memory":
            return .memory
        case "delegating", "delegate", "subagent", "subtask", "swarm":
            return .delegating
        case "compacting", "compact", "context_compacted", "context_compaction":
            return .compacting
        case "analyzing", "thinking", "planning", "reasoning", "synthesizing":
            return .analyzing
        case "working", "tool", "processing":
            return .working
        default:
            return nil
        }
    }

    /// Classifies a structured tool `capability_id` or tool name into a calm semantic stage.
    /// Operates strictly on structured tool identifiers — never user prompt text.
    static func from(capabilityID: String) -> MacExecutionStage {
        let normalized = capabilityID
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .replacingOccurrences(of: "-", with: "_")
            .replacingOccurrences(of: ".", with: "_")
            .replacingOccurrences(of: "/", with: "_")

        if normalized.isEmpty {
            return .working
        }

        if normalized == "context_compacted" || normalized.contains("compact") {
            return .compacting
        }

        if normalized.contains("subagent")
            || normalized.contains("delegate")
            || normalized.contains("spawn")
            || normalized.contains("swarm")
            || normalized.contains("workflow")
            || normalized == "task"
            || normalized.hasSuffix("_task") {
            return .delegating
        }

        if normalized.contains("memory")
            || normalized.contains("recall")
            || normalized.contains("knowledge")
            || normalized.contains("skill")
            || normalized.contains("note") {
            return .memory
        }

        if normalized.contains("web")
            || normalized.contains("browser")
            || normalized.contains("fetch")
            || normalized.contains("http")
            || normalized.contains("url")
            || normalized.contains("cdp") {
            return .webSearch
        }

        if normalized == "git"
            || normalized.hasPrefix("git_")
            || normalized.contains("_git_")
            || normalized.contains("diff")
            || normalized.contains("commit")
            || normalized == "status" {
            return .git
        }

        if normalized.contains("edit")
            || normalized.contains("write")
            || normalized.contains("patch")
            || normalized.contains("replace")
            || normalized.contains("create_file")
            || normalized.contains("delete_file")
            || normalized.contains("remove_file")
            || normalized.contains("rename")
            || normalized.contains("apply")
            || normalized.contains("insert")
            || normalized.contains("append") {
            return .editing
        }

        if normalized.contains("bash")
            || normalized.contains("shell")
            || normalized.contains("command")
            || normalized.contains("terminal")
            || normalized.contains("pty")
            || normalized.contains("exec")
            || normalized.contains("run_")
            || normalized == "run"
            || normalized.contains("test")
            || normalized.contains("build") {
            return .running
        }

        if normalized.contains("grep")
            || normalized.contains("ripgrep")
            || normalized.contains("glob")
            || normalized.contains("find")
            || normalized.contains("list_dir")
            || normalized.contains("list_")
            || normalized == "list"
            || normalized.contains("search") {
            return .searching
        }

        if normalized.contains("read")
            || normalized.contains("view")
            || normalized.contains("inspect")
            || normalized.contains("outline")
            || normalized.contains("lsp")
            || normalized.contains("symbol")
            || normalized.contains("definition")
            || normalized.contains("reference")
            || normalized.contains("stat")
            || normalized.contains("tree") {
            return .reading
        }

        return .working
    }

    var symbolName: String {
        switch self {
        case .reading: return "doc.text"
        case .searching: return "magnifyingglass"
        case .editing: return "pencil.line"
        case .git: return "arrow.triangle.merge"
        case .running: return "terminal"
        case .webSearch: return "globe"
        case .memory: return "brain.head.profile"
        case .delegating: return "arrow.triangle.branch"
        case .compacting: return "arrow.down.right.and.arrow.up.left"
        case .analyzing: return "sparkles"
        case .working: return "wrench.and.screwdriver"
        }
    }

    var runningNarrative: String {
        switch self {
        case .reading:
            return String(localized: "process.stage.running.reading", defaultValue: "Reading code…")
        case .searching:
            return String(localized: "process.stage.running.searching", defaultValue: "Searching codebase…")
        case .editing:
            return String(localized: "process.stage.running.editing", defaultValue: "Editing files…")
        case .git:
            return String(localized: "process.stage.running.git", defaultValue: "Checking Git…")
        case .running:
            return String(localized: "process.stage.running.command", defaultValue: "Running command…")
        case .webSearch:
            return String(localized: "process.stage.running.web", defaultValue: "Searching web…")
        case .memory:
            return String(localized: "process.stage.running.memory", defaultValue: "Consulting memory…")
        case .delegating:
            return String(localized: "process.stage.running.delegating", defaultValue: "Delegating subtask…")
        case .compacting:
            return String(localized: "process.stage.running.compacting", defaultValue: "Compacting context…")
        case .analyzing:
            return String(localized: "process.stage.running.analyzing_request", defaultValue: "Analyzing request…")
        case .working:
            return String(localized: "process.stage.running.working", defaultValue: "Working on task…")
        }
    }

    static var draftingReplyNarrative: String {
        String(localized: "process.stage.running.drafting_reply", defaultValue: "Drafting reply…")
    }

    var groupTitle: String {
        switch self {
        case .reading:
            return String(localized: "process.stage.group.reading", defaultValue: "Reading code")
        case .searching:
            return String(localized: "process.stage.group.searching", defaultValue: "Searching codebase")
        case .editing:
            return String(localized: "process.stage.group.editing", defaultValue: "Editing files")
        case .git:
            return String(localized: "process.stage.group.git", defaultValue: "Git operations")
        case .running:
            return String(localized: "process.stage.group.command", defaultValue: "Running commands")
        case .webSearch:
            return String(localized: "process.stage.group.web", defaultValue: "Searching web")
        case .memory:
            return String(localized: "process.stage.group.memory", defaultValue: "Consulting memory")
        case .delegating:
            return String(localized: "process.stage.group.delegating", defaultValue: "Delegating subtasks")
        case .compacting:
            return String(localized: "process.stage.group.compacting", defaultValue: "Context compaction")
        case .analyzing:
            return String(localized: "process.stage.group.analyzing", defaultValue: "Analyzing")
        case .working:
            return String(localized: "process.stage.group.working", defaultValue: "Tool activity")
        }
    }

    func completedFragment(count: Int) -> String {
        let value = Int64(max(0, count))
        switch self {
        case .reading:
            return String(format: String(localized: "process.stage.done.reading", defaultValue: "Read %lld"), value)
        case .searching:
            return String(format: String(localized: "process.stage.done.searching", defaultValue: "Searched %lld"), value)
        case .editing:
            return String(format: String(localized: "process.stage.done.editing", defaultValue: "Edited %lld"), value)
        case .git:
            return String(format: String(localized: "process.stage.done.git", defaultValue: "Git %lld"), value)
        case .running:
            return String(format: String(localized: "process.stage.done.command", defaultValue: "Ran %lld commands"), value)
        case .webSearch:
            return String(format: String(localized: "process.stage.done.web", defaultValue: "Searched %lld"), value)
        case .memory:
            return String(format: String(localized: "process.stage.done.memory", defaultValue: "Memory %lld"), value)
        case .delegating:
            return String(format: String(localized: "process.stage.done.delegating", defaultValue: "Delegated %lld"), value)
        case .compacting:
            return String(localized: "process.stage.done.compacting", defaultValue: "Compacted context")
        case .analyzing:
            return String(format: String(localized: "process.stage.done.analyzing", defaultValue: "Analyzed %lld"), value)
        case .working:
            return String(format: String(localized: "process.stage.done.working", defaultValue: "%lld steps"), value)
        }
    }

    static func betweenToolsNarrative(completedSteps: Int) -> String {
        if completedSteps > 0 {
            return draftingReplyNarrative
        }
        return MacExecutionStage.analyzing.runningNarrative
    }

    static func stepCountLabel(_ count: Int) -> String {
        String(
            format: String(localized: "process.stage.step_count", defaultValue: "%lld steps"),
            Int64(max(0, count))
        )
    }

    static func completedSummary(stages: [MacExecutionStage]) -> String? {
        guard !stages.isEmpty else { return nil }
        var order: [MacExecutionStage] = []
        var counts: [MacExecutionStage: Int] = [:]
        for stage in stages {
            if counts[stage] == nil {
                order.append(stage)
            }
            counts[stage, default: 0] += 1
        }
        var selected = Array(order.prefix(3))
        if order.contains(.compacting), !selected.contains(.compacting) {
            selected.append(.compacting)
        }
        let fragments = selected.compactMap { stage -> String? in
            guard let count = counts[stage], count > 0 else { return nil }
            return stage.completedFragment(count: count)
        }
        if !fragments.isEmpty {
            return fragments.joined(separator: " · ")
        }
        return String(
            format: String(localized: "process.stage.done.summary_steps", defaultValue: "Execution · %lld steps"),
            Int64(stages.count)
        )
    }

    static func conciseTarget(from uriOrPath: String?) -> String? {
        guard let raw = uriOrPath?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        let candidate: String
        if let url = URL(string: raw), let scheme = url.scheme?.lowercased() {
            if scheme == "http" || scheme == "https" {
                candidate = url.host ?? raw
            } else if scheme == "file" {
                candidate = url.lastPathComponent
            } else {
                candidate = (raw as NSString).lastPathComponent
            }
        } else {
            candidate = (raw as NSString).lastPathComponent
        }
        let cleaned = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty, cleaned != "/" else { return nil }
        if cleaned.count <= 28 {
            return cleaned
        }
        return String(cleaned.prefix(25)) + "…"
    }

    static func formattedDuration(seconds: Int) -> String? {
        guard seconds > 0 else { return nil }
        if seconds < 60 {
            return "\(seconds)s"
        }
        let minutes = seconds / 60
        let remainder = seconds % 60
        return remainder > 0 ? "\(minutes)m \(remainder)s" : "\(minutes)m"
    }
}

nonisolated enum MacAssistantProcessTitlePolicy {
    static func title(
        traces: [MacAssistantTrace],
        isStreaming: Bool
    ) -> String {
        let toolTraces = traces.filter { $0.kind == .tool }

        if isStreaming {
            if let runningTool = toolTraces.last(where: { $0.state == .running || $0.state == .waiting }) {
                return MacExecutionStage.from(capabilityID: runningTool.capabilityID).runningNarrative
            }
            if let lastTool = toolTraces.last {
                return MacExecutionStage.from(capabilityID: lastTool.capabilityID).runningNarrative
            }
            if traces.contains(where: { $0.kind == .thinking }) {
                return String(localized: "Thinking")
            }
            return MacExecutionStage.analyzing.runningNarrative
        }

        if !toolTraces.isEmpty {
            let stages = toolTraces.map { MacExecutionStage.from(capabilityID: $0.capabilityID) }
            if let summary = MacExecutionStage.completedSummary(stages: stages) {
                return summary
            }
            return String(
                format: String(localized: "process.stage.done.summary_steps", defaultValue: "Execution · %lld steps"),
                Int64(toolTraces.count)
            )
        }

        // Tool names and status strings are not evidence of model reasoning.
        guard traces.contains(where: { $0.kind == .thinking }) else {
            if !traces.isEmpty, traces.allSatisfy({ $0.kind == .status }) {
                return String(localized: "Status")
            }
            return String(localized: "Activity")
        }
        return String(localized: "Thinking Process")
    }
}

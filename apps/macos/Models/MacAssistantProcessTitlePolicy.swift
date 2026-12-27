// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Chooses calm, stage-oriented localized headings and phase summaries for assistant activity UI.

import Foundation

nonisolated enum MacExecutionStage: String, CaseIterable, Hashable, Sendable {
    case reading
    case searching
    case editing
    case git
    case building
    case testing
    case inspectingDevice = "inspecting_device"
    case running
    case desktop
    case webSearch = "web_search"
    case skill
    case memory
    case savingMemory
    case delegating
    case compacting
    case analyzing
    case working

    /// Current journal and history entries carry the same Core classification.
    /// Older entries use the generated capability table, never rendered text.
    static func from(capabilityID: String, executionStage: String? = nil) -> Self {
        let stage = executionStage ?? CorePresentationPolicy.toolStage(capabilityID)
        switch stage {
        case "command": return .running
        case "web": return .webSearch
        case "toolLookup": return .searching
        case "savingMemory": return .savingMemory
        default: return Self(rawValue: stage) ?? .working
        }
    }

    var symbolName: String {
        switch self {
        case .reading: return "doc.text"
        case .searching: return "magnifyingglass"
        case .editing: return "pencil.line"
        case .git: return "arrow.triangle.merge"
        case .building: return "hammer"
        case .testing: return "checkmark.seal"
        case .inspectingDevice: return "iphone"
        case .running: return "terminal"
        case .desktop: return "macwindow"
        case .webSearch: return "globe"
        case .skill: return "wand.and.stars"
        case .memory: return "brain.head.profile"
        case .savingMemory: return "bookmark"
        case .delegating: return "arrow.triangle.branch"
        case .compacting: return "arrow.down.right.and.arrow.up.left"
        case .analyzing: return "sparkles"
        case .working: return "wrench.and.screwdriver"
        }
    }

    var runningNarrative: String {
        switch self {
        case .reading:
            return String(localized: "process.stage.running.reading", defaultValue: "Reading files…")
        case .searching:
            return String(localized: "process.stage.running.searching", defaultValue: "Searching codebase…")
        case .editing:
            return String(localized: "process.stage.running.editing", defaultValue: "Editing files…")
        case .git:
            return String(localized: "process.stage.running.git", defaultValue: "Checking Git…")
        case .building:
            return String(localized: "process.stage.running.building", defaultValue: "Building project…")
        case .testing:
            return String(localized: "process.stage.running.testing", defaultValue: "Running tests…")
        case .inspectingDevice:
            return String(localized: "process.stage.running.inspecting_device", defaultValue: "Inspecting device UI…")
        case .running:
            return String(localized: "process.stage.running.command", defaultValue: "Running command…")
        case .desktop:
            return String(localized: "process.stage.running.desktop", defaultValue: "Controlling desktop…")
        case .webSearch:
            return String(localized: "process.stage.running.web", defaultValue: "Searching web…")
        case .skill:
            return String(localized: "process.stage.running.skill", defaultValue: "Loading skill…")
        case .memory:
            return String(localized: "process.stage.running.memory", defaultValue: "Consulting memory…")
        case .savingMemory:
            return String(localized: "process.stage.running.savingMemory", defaultValue: "Saving memories…")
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
            return String(localized: "process.stage.group.reading", defaultValue: "Reading files")
        case .searching:
            return String(localized: "process.stage.group.searching", defaultValue: "Searching codebase")
        case .editing:
            return String(localized: "process.stage.group.editing", defaultValue: "Editing files")
        case .git:
            return String(localized: "process.stage.group.git", defaultValue: "Git operations")
        case .building:
            return String(localized: "process.stage.group.building", defaultValue: "Building project")
        case .testing:
            return String(localized: "process.stage.group.testing", defaultValue: "Running tests")
        case .inspectingDevice:
            return String(localized: "process.stage.group.inspecting_device", defaultValue: "Device inspection")
        case .running:
            return String(localized: "process.stage.group.command", defaultValue: "Running commands")
        case .desktop:
            return String(localized: "process.stage.group.desktop", defaultValue: "Desktop actions")
        case .webSearch:
            return String(localized: "process.stage.group.web", defaultValue: "Searching web")
        case .skill:
            return String(localized: "Skills")
        case .memory:
            return String(localized: "process.stage.group.memory", defaultValue: "Consulting memory")
        case .savingMemory:
            return String(localized: "process.stage.group.savingMemory", defaultValue: "Save memories")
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
        case .building:
            return String(format: String(localized: "process.stage.done.building", defaultValue: "Built %lld"), value)
        case .testing:
            return String(format: String(localized: "process.stage.done.testing", defaultValue: "Tested %lld"), value)
        case .inspectingDevice:
            return String(format: String(localized: "process.stage.done.inspecting_device", defaultValue: "Device %lld"), value)
        case .running:
            if value == 1 { return String(localized: "Ran a command", table: "Chat") }
            return String(format: String(localized: "process.stage.done.command", defaultValue: "Ran %lld commands"), value)
        case .desktop:
            return String(format: String(localized: "process.stage.done.desktop", defaultValue: "Desktop %lld"), value)
        case .webSearch:
            return String(format: String(localized: "process.stage.done.web", defaultValue: "Searched %lld"), value)
        case .skill:
            return "\(String(localized: "Skills")) · \(value)"
        case .memory:
            return String(format: String(localized: "process.stage.done.memory", defaultValue: "Memory %lld"), value)
        case .savingMemory:
            return String(format: String(localized: "process.stage.done.savingMemory", defaultValue: "Saved %lld to memory"), value)
        case .delegating:
            return String(format: String(localized: "process.stage.done.delegating", defaultValue: "Delegated %lld"), value)
        case .compacting:
            return String(localized: "process.stage.done.compacting", defaultValue: "Compacted context")
        case .analyzing:
            return String(format: String(localized: "process.stage.done.analyzing", defaultValue: "Analyzed %lld"), value)
        case .working:
            if value == 1 { return String(localized: "Completed one step", table: "Chat") }
            return String(format: String(localized: "process.stage.done.working", defaultValue: "%lld steps"), value)
        }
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
        // Long runs use the total rather than silently dropping the later kinds.
        if order.count <= 3 {
            return order.map { $0.completedFragment(count: counts[$0, default: 0]) }
                .joined(separator: " · ")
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

    /// Returns a concrete, non-generic tool action heading when Rust Core supplied
    /// a specific action+target title (e.g. "Open NeteaseMusic.app", "Gradle :app:assembleDebug").
    /// Returns `nil` when the title is empty or just a bare tool/placeholder name so callers
    /// can cleanly fall back to the semantic stage narrative.
    static func concreteToolHeading(title: String?, capabilityID: String) -> String? {
        guard let raw = title?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        let lower = raw.lowercased()
        let capLower = capabilityID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower == capLower
            || lower == "tool"
            || lower == "processing"
            || lower == "working"
            || lower == "running" {
            return nil
        }
        return raw
    }

    static func formattedDuration(seconds: Int) -> String? {
        guard seconds > 0 else { return nil }
        return Duration.seconds(seconds).formatted(
            .units(allowed: [.minutes, .seconds], width: .narrow, zeroValueUnits: .hide)
        )
    }
}

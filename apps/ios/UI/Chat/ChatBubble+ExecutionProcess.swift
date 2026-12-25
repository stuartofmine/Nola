// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Canonical execution process container, core task projection, thinking disclosure, and skill summary views for ChatBubble.
//
import SwiftUI
import UIKit

struct ChatCoreTaskProjectionView: View {
    let projection: AgentCoreTaskProjection
    let parentConversationID: String?
    var showsSummary = true
    let controls: [IOSConversationProjectionV1.TaskControlPart]
    let onOpenResult: (AppleTaskChildDestination) -> Void
    let onCancel: (String) -> Void
    let onSendGuidance: (String, String) -> Void
    @Environment(\.colorScheme) private var colorScheme
    @State private var guidanceDrafts: [String: String] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(projection.orderedTasks) { task in
                VStack(alignment: .leading, spacing: 7) {
                    if showsSummary {
                        HStack(spacing: 8) {
                            Image(systemName: icon(for: task)).foregroundStyle(color(for: task))
                            Text(title(for: task)).font(.subheadline.weight(.semibold))
                            Spacer(minLength: 8)
                            Text(status(for: task.state)).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        }
                        if let routingPill = task.routingPillText {
                            Text(routingPill)
                                .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                                .lineLimit(1).truncationMode(.middle)
                                .padding(.horizontal, 6).padding(.vertical, 1.5)
                                .background(DesignTokens.choiceFillColor, in: Capsule())
                                .overlay(Capsule().strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.5))
                                .accessibilityIdentifier("ios-task-card-routing-" + task.id)
                        }
                        if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal {
                            Label(stallKind.displayMessage(statusMessage: task.trimmedStatusMessage), systemImage: stallKind.iconName)
                                .font(.caption.weight(.medium)).foregroundStyle(stallKind.tint).fixedSize(horizontal: false, vertical: true)
                        } else if let line = (task.currentStep ?? task.trimmedStatusMessage), !task.state.isTerminal {
                            Text(line).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        if let progress = task.progress, !task.state.isTerminal {
                            ProgressView(value: progress).tint(color(for: task))
                        }
                    }
                    if let pending = projection.guidanceQueue(for: task.id)?.pending.last {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(NSLocalizedString("chat.task.guidance.pending", value: "Guidance pending", comment: "Queued task guidance status"))
                                .font(.caption2.weight(.semibold)).foregroundStyle(.tint)
                            Text(pending.content).font(.caption).foregroundStyle(.secondary).lineLimit(3)
                        }
                    }
                    if controls.contains(where: { $0.taskID == task.id && $0.supportsGuidance && $0.parentRunID?.isEmpty == false }),
                       task.kind == .agent, !task.state.isTerminal, !task.cancelRequested {
                        HStack(spacing: 8) {
                            TextField(NSLocalizedString("chat.task.guidance.placeholder", value: "Guide this task", comment: "Task guidance input placeholder"),
                                      text: Binding(get: { guidanceDrafts[task.id] ?? "" }, set: { guidanceDrafts[task.id] = $0 }))
                                .font(.caption).nolaInputFieldSurface().submitLabel(.send).onSubmit { sendGuidance(task.id) }
                            Button { sendGuidance(task.id) } label: {
                                Image(systemName: "arrow.up.circle.fill").frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                            }
                            .buttonStyle(.borderless).disabled(guidanceText(for: task.id).isEmpty)
                            .accessibilityLabel(NSLocalizedString("chat.task.guidance.send", value: "Send guidance", comment: "Send task guidance"))
                        }
                    }
                    HStack(spacing: 12) {
                        if task.kind == .agent, let child = task.lineage?.childSessionID, !child.isEmpty, let parentConversationID,
                           let parentRunID = controls.first(where: { $0.taskID == task.id })?.parentRunID, !parentRunID.isEmpty {
                            Button {
                                onOpenResult(AppleTaskChildDestination(parentConversationID: parentConversationID,
                                    parentRunID: parentRunID, taskID: task.id, childConversationID: child))
                            } label: {
                                Label(NSLocalizedString("chat.task.open_result", value: "Open result", comment: "Open Core task result"),
                                      systemImage: "arrow.up.right.square")
                                    .frame(minHeight: 44).contentShape(Rectangle())
                            }
                            .font(.caption.weight(.medium)).accessibilityIdentifier("chat.task.openResult.\(task.id)")
                        }
                        Spacer(minLength: 0)
                        if controls.contains(where: { $0.taskID == task.id && $0.supportsCancellation && $0.parentRunID?.isEmpty == false }),
                           !task.state.isTerminal && !task.cancelRequested {
                            Button { onCancel(task.id) } label: {
                                Text(NSLocalizedString("chat.task.cancel", value: "Cancel", comment: "Cancel Core task"))
                                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                            }
                            .font(.caption.weight(.medium)).buttonStyle(.borderless)
                        }
                    }
                }
                .padding(11)
                .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("chat.task.\(task.id)")
            }
        }
    }

    private func title(for task: AgentCoreTaskHandle) -> String {
        if let custom = task.lineage?.title?.nonEmpty { return custom }
        switch task.kind {
        case .agent: return NSLocalizedString("chat.task.agent", value: "Background agent", comment: "Core task kind")
        case .tool: return NSLocalizedString("chat.task.tool", value: "Background tool", comment: "Core task kind")
        case .skill: return NSLocalizedString("chat.task.skill", value: "Skill task", comment: "Core task kind")
        case .dataRefresh: return NSLocalizedString("chat.task.data_refresh", value: "Data refresh", comment: "Core task kind")
        }
    }

    private func status(for state: AgentCoreTaskState) -> String {
        switch state {
        case .queued: String(localized: "chat.task.state.queued")
        case .running: String(localized: "chat.task.state.running")
        case .waiting: String(localized: "chat.task.state.waiting")
        case .suspended: String(localized: "chat.task.state.suspended")
        case .retryWaiting: String(localized: "chat.task.state.retry_waiting")
        case .completed: String(localized: "chat.task.state.completed")
        case .sealed: String(localized: "chat.task.state.sealed")
        case .failed: String(localized: "chat.task.state.failed")
        case .cancelled: String(localized: "chat.task.state.cancelled")
        }
    }

    private func icon(for task: AgentCoreTaskHandle) -> String {
        if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal { return stallKind.iconName }
        switch task.state {
        case .sealed: return "archivebox"
        case .completed: return "checkmark.circle.fill"
        case .failed, .cancelled: return "xmark.circle.fill"
        default:
            switch task.kind {
            case .agent: return "person.crop.circle.badge.clock"
            case .tool: return "gearshape.2"
            case .skill: return "wand.and.stars"
            case .dataRefresh: return "arrow.clockwise"
            }
        }
    }

    private func color(for task: AgentCoreTaskHandle) -> Color {
        if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal { return stallKind.tint }
        switch task.state {
        case .sealed, .cancelled: return .secondary
        case .completed: return .green
        case .failed: return .red
        case .suspended, .retryWaiting: return .orange
        case .queued, .running, .waiting: return .accentColor
        }
    }

    private func guidanceText(for taskId: String) -> String {
        (guidanceDrafts[taskId] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func sendGuidance(_ taskId: String) {
        let content = guidanceText(for: taskId)
        guard !content.isEmpty, controls.contains(where: { $0.taskID == taskId && $0.supportsGuidance }),
              let task = projection.tasks[taskId], !task.state.isTerminal, !task.cancelRequested else { return }
        guidanceDrafts[taskId] = ""
        onSendGuidance(taskId, content)
    }
}

nonisolated func resolveActiveHostPermissionEventID(
    requestID: String?,
    waitingEventIDs: [String],
    permissionOwners: [(requestID: String, toolCallID: String)]
) -> String? {
    guard let requestID else { return nil }
    let owners = permissionOwners.filter { $0.requestID == requestID }
    guard owners.count == 1, let owner = owners.first, waitingEventIDs.contains(owner.toolCallID) else { return nil }
    return owner.toolCallID
}

nonisolated struct IOSMessagePartReadingKey: Hashable {
    let source, conversation, message, part: String
}

/// Semantic execution stage classified strictly from concrete tool capability IDs / names.
nonisolated enum IOSExecutionStage: String, CaseIterable, Equatable, Hashable, Sendable {
    case reading, searching, toolLookup, skill, desktop, editing, git, command
    case web, memory, savingMemory, delegating, compacting, analyzing, working

    static func classify(toolName: String) -> IOSExecutionStage {
        let stage = CorePresentationPolicy.toolStage(toolName)
        return ["building", "testing", "inspectingDevice"].contains(stage) ? .command : (Self(rawValue: stage) ?? .working)
    }

    private var meta: (icon: String, active: String, group: String) {
        switch self {
        case .reading: ("doc.text", "Reading files…", "Reading")
        case .toolLookup: ("wrench.and.screwdriver", "Finding tools…", "Find tools")
        case .skill: ("wand.and.stars", "Loading skill…", "Skills")
        case .desktop: ("macwindow", "Controlling desktop…", "Desktop actions")
        case .searching: ("magnifyingglass", "Searching codebase…", "Searching")
        case .editing: ("pencil.line", "Editing files…", "Editing")
        case .git: ("arrow.triangle.branch", "Checking Git state…", "Git")
        case .command: ("terminal", "Running commands…", "Commands")
        case .web: ("globe", "Searching the web…", "Web lookup")
        case .memory: ("brain", "Checking memory…", "Memory")
        case .savingMemory: ("bookmark", "Saving memories…", "Save memories")
        case .delegating: ("person.2", "Coordinating sub-tasks…", "Delegation")
        case .compacting: ("rectangle.compress.vertical", "Compacting context…", "Compacted context")
        case .analyzing: ("sparkles", "Thinking", "Analysis")
        case .working: ("gearshape", "Working on step…", "Actions")
        }
    }

    var iconName: String { meta.icon }
    var activeNarrativeKey: String { self == .analyzing ? "chat.thinking.active" : "chat.execution.stage.\(rawValue).active" }
    var groupHeaderKey: String { "chat.execution.stage.\(rawValue).group" }

    func activeNarrative(bundle: Bundle = .main) -> String {
        NSLocalizedString(activeNarrativeKey, bundle: bundle, value: meta.active, comment: "Active execution stage narrative")
    }

    func groupHeader(bundle: Bundle = .main) -> String {
        NSLocalizedString(groupHeaderKey, bundle: bundle, value: meta.group, comment: "Expanded execution stage group header")
    }
}

enum ChatExecutionProcessPolicy {
    static func heading(live: Bool, currentTitle: String?, containsTools: Bool, hasReasoning: Bool = false) -> String {
        if live {
            if let active = currentTitle?.nonEmpty { return active }
            return (hasReasoning || !containsTools)
                ? L10n.chatThinkingActive
                : NSLocalizedString("chat.processing", value: "Processing", comment: "Run remains active between steps")
        }
        return (hasReasoning || !containsTools)
            ? L10n.chatThinkingProcess
            : NSLocalizedString("chat.execution_process", value: "Execution process", comment: "Ordered reasoning and tools")
    }

    static func isTerminal(_ state: IOSConversationProjectionV1.ActivityState) -> Bool {
        switch state { case .completed, .sealed, .cancelled, .failed: true; default: false }
    }

    static func activityTitle(_ state: IOSConversationProjectionV1.ActivityState) -> String {
        let key = switch state {
        case .pending: "chat.host_tool.status.pending"
        case .running: "chat.host_tool.status.running"
        case .waitingForPermission: "chat.host_tool.status.permission_required"
        case .waitingForInput: "chat.host_tool.status.waiting_input"
        case .completed: "chat.host_tool.status.succeeded"
        case .sealed: "chat.task.state.sealed"
        case .cancelled: "chat.host_tool.status.cancelled"
        case .failed: "chat.step.failed"
        }
        return NSLocalizedString(key, comment: "Canonical activity status")
    }

    static func displayTitle(_ displayKey: String, fallbackKey: String) -> String {
        let missing = "__nola_missing_activity_translation__"
        let value = Bundle.main.localizedString(forKey: displayKey, value: missing, table: nil)
        return value == missing ? NSLocalizedString(fallbackKey, comment: "Canonical activity") : value
    }

    static func errorTitle(displayKey: String, localize: (String) -> String? = { key in
        let missing = "__nola_missing_step_error_translation__"
        let value = Bundle.main.localizedString(forKey: key, value: missing, table: nil)
        return value == missing ? nil : value
    }) -> String {
        localize(displayKey) ?? localize("chat.step.failed") ?? "This step failed"
    }

    static func taskControlShowsSummary(taskID: String, parts: [IOSConversationProjectionV1.Part]) -> Bool {
        !parts.contains { if case .task(_, _, let existingID, _, _, _, _, _, _) = $0 { return existingID == taskID }; return false }
    }

    static func segments(_ parts: [IOSConversationProjectionV1.Part]) -> [AppleMessagePartFlowSegment<IOSConversationProjectionV1.Part>] {
        AppleMessagePartFlow.segments(parts, id: { $0.partID }, kind: {
            switch $0 { case .reasoning: .reasoning; case .tool: .tool; default: .content }
        })
    }

    static func segmentExpanded(choices: [Bool], liveReasoning: Bool) -> Bool {
        AppleMessagePartFlow.isExpanded(choices: choices, defaultExpanded: false)
    }

    static func isSegmentLive(
        _ segment: AppleMessagePartFlowSegment<IOSConversationProjectionV1.Part>,
        in segments: [AppleMessagePartFlowSegment<IOSConversationProjectionV1.Part>],
        runActive: Bool
    ) -> Bool {
        guard runActive, segment.kind == .process, segments.last?.id == segment.id else { return false }
        return segment.parts.contains {
            switch $0 {
            case .reasoning(let reasoning): return !isTerminal(reasoning.state)
            case .tool: return true
            default: return false
            }
        }
    }

    static func liveReasoning(_ parts: [IOSConversationProjectionV1.Part], live: Bool) -> [IOSConversationProjectionV1.Part] {
        guard live else { return [] }
        return parts.filter {
            guard case .reasoning(let reasoning) = $0 else { return false }
            return reasoning.state == .running && !(reasoning.summary ?? "").isEmpty
        }
    }
}

struct ChatCanonicalExecutionProcess: View {
    private enum ExpandedProcessEntry: Identifiable {
        case reasoning(IOSConversationProjectionV1.Part, IOSConversationProjectionV1.ReasoningPart)
        case toolGroup(id: String, stage: IOSExecutionStage, items: [(IOSConversationProjectionV1.Part, IOSConversationProjectionV1.ToolPart)])
        var id: String {
            switch self {
            case .reasoning(let part, _): "r:\(part.partID)"
            case .toolGroup(let id, _, _): "g:\(id)"
            }
        }
    }

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let parts: [IOSConversationProjectionV1.Part]
    let events: [HostAgentToolEvent]
    let activities: [AgentTraceActivity]
    let isLive: Bool
    var hasStartedText: Bool = false
    @Binding var expanded: Bool
    let toolExpanded: (String) -> Binding<Bool>
    let technicalExpanded: (String) -> Binding<Bool>
    let reader: (String) -> Binding<HostToolTextSnapshot?>
    @State private var thinkingStartedAt: Date?
    @State private var thinkingDurationSeconds: Int?
    @State private var shimmerPhase: CGFloat = -0.8

    private var activeTool: IOSConversationProjectionV1.ToolPart? {
        guard isLive else { return nil }
        for part in parts.reversed() {
            if case .tool(let tool) = part, [.running, .pending].contains(tool.state) { return tool }
        }
        return nil
    }

    private var activeStage: IOSExecutionStage? { activeTool.map { IOSExecutionStage.classify(toolName: $0.capabilityID) } }
    private var containsTools: Bool { parts.contains { if case .tool = $0 { true } else { false } } }
    private var hasReasoning: Bool { parts.contains { if case .reasoning = $0 { true } else { false } } }

    private var latestLiveThinkingSummary: String? {
        guard isLive && !hasStartedText else { return nil }
        for part in parts.reversed() {
            if case .reasoning(let reasoning) = part, let summary = reasoning.summary?.nonEmpty { return summary }
        }
        return nil
    }

    private var activeThinkingSummary: String? {
        guard activeStage == nil else { return nil }
        return latestLiveThinkingSummary
    }
    private var isActivelyThinking: Bool { activeThinkingSummary != nil }

    private static let headingPrefixRegex = try? NSRegularExpression(pattern: #"(?m)^\s*#{1,6}\s+"#)
    private static let boldRegex = try? NSRegularExpression(pattern: #"\*\*(.+?)\*\*"#)
    private static let inlineCodeRegex = try? NSRegularExpression(pattern: #"`([^`]+)`"#)
    private static let multiNewlineRegex = try? NSRegularExpression(pattern: #"\n{3,}"#)

    private static func cleanLivePreview(_ raw: String) -> String {
        var s = raw
        if let re = headingPrefixRegex {
            s = re.stringByReplacingMatches(in: s, range: NSRange(s.startIndex..., in: s), withTemplate: "")
        }
        if let re = boldRegex {
            s = re.stringByReplacingMatches(in: s, range: NSRange(s.startIndex..., in: s), withTemplate: "$1")
        }
        if let re = inlineCodeRegex {
            s = re.stringByReplacingMatches(in: s, range: NSRange(s.startIndex..., in: s), withTemplate: "$1")
        }
        if let re = multiNewlineRegex {
            s = re.stringByReplacingMatches(in: s, range: NSRange(s.startIndex..., in: s), withTemplate: "\n\n")
        }
        return s.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var activeThinkingHeading: String? {
        guard let detail = activeThinkingSummary else { return nil }
        // Bound scan to the tail so 5+ minute reasoning streams stay O(1) on the main thread.
        let tail = detail.count > 2048 ? String(detail.suffix(2048)) : detail
        for rawLine in tail.split(separator: "\n", omittingEmptySubsequences: true).reversed() {
            let line = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !line.isEmpty else { continue }
            if line.hasPrefix("**") {
                var stripped = String(line.dropFirst(2))
                if stripped.hasSuffix(":") || stripped.hasSuffix("：") { stripped = String(stripped.dropLast()) }
                if stripped.hasSuffix("**") {
                    let heading = String(stripped.dropLast(2)).trimmingCharacters(in: .whitespacesAndNewlines)
                    if (3...60).contains(heading.count) { return heading }
                }
            }
            if line.hasPrefix("#") {
                let heading = line.drop(while: { $0 == "#" || $0 == " " }).replacingOccurrences(of: "*", with: "").trimmingCharacters(in: .whitespacesAndNewlines)
                if (3...60).contains(heading.count) { return heading }
            }
        }
        return nil
    }

    private var activeToolIntentTitle: String? {
        guard let tool = activeTool else { return nil }
        if case .object(let dict) = tool.input, case .string(let desc) = dict["description"], let trimmed = desc.nonEmpty { return trimmed }
        let title = tool.title.trimmingCharacters(in: .whitespacesAndNewlines)
        return (!title.isEmpty && title.caseInsensitiveCompare(tool.capabilityID) != .orderedSame) ? title : nil
    }

    private var processHeading: String {
        if !isLive && !hasReasoning && parts.count == 1, case .tool(let tool) = parts[0] {
            return localizedHostToolDisplayName(tool.capabilityID)
        }
        return ChatExecutionProcessPolicy.heading(
            live: isLive && !hasStartedText,
            currentTitle: activeToolIntentTitle ?? activeStage?.activeNarrative(),
            containsTools: containsTools, hasReasoning: hasReasoning)
    }

    private func headingText(at now: Date) -> String {
        if isActivelyThinking {
            let elapsed = max(0, Int(now.timeIntervalSince(thinkingStartedAt ?? now)))
            if elapsed >= 1 {
                return String(format: NSLocalizedString("chat.thinking.live_seconds", value: "Thinking · %ds", comment: "Live thinking duration"), elapsed)
            }
            return processHeading
        }
        if let secs = thinkingDurationSeconds, secs >= 1, !containsTools {
            return String(format: NSLocalizedString("chat.thinking.thought_for_seconds", value: "Thought for %ds", comment: "Completed thinking duration"), secs)
        }
        return processHeading
    }

    private var expandedEntries: [ExpandedProcessEntry] {
        var result: [ExpandedProcessEntry] = []
        var pendingStage: IOSExecutionStage?
        var pendingItems: [(IOSConversationProjectionV1.Part, IOSConversationProjectionV1.ToolPart)] = []
        func flushTools() {
            guard let stage = pendingStage, !pendingItems.isEmpty else { return }
            result.append(.toolGroup(id: "\(stage.rawValue):\(pendingItems[0].0.partID)", stage: stage, items: pendingItems))
            pendingStage = nil; pendingItems = []
        }
        for part in parts {
            switch part {
            case .reasoning(let reasoning):
                flushTools()
                if let summary = reasoning.summary, !summary.isEmpty { result.append(.reasoning(part, reasoning)) }
            case .tool(let tool):
                let stage = IOSExecutionStage.classify(toolName: tool.capabilityID)
                if pendingStage == stage { pendingItems.append((part, tool)) }
                else { flushTools(); pendingStage = stage; pendingItems = [(part, tool)] }
            default: break
            }
        }
        flushTools()
        return result
    }

    private var activeReasoningID: String? {
        let reasoning = parts.filter { if case .reasoning(let r) = $0 { return !(r.summary ?? "").isEmpty }; return false }
        if isLive {
            return reasoning.last(where: { if case .reasoning(let r) = $0 { return r.state == .running }; return false })?.partID ?? reasoning.last?.partID
        }
        return reasoning.count == 1 ? reasoning.first?.partID : nil
    }

    static func liveReasoningTail(_ raw: String, maxChars: Int = 1800, maxLines: Int = 14) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let suffixStr = trimmed.count > maxChars ? String(trimmed.suffix(maxChars)) : trimmed
        let lines = suffixStr.split(separator: "\n", omittingEmptySubsequences: false)
        if lines.count > maxLines { return "…\n" + lines.suffix(maxLines).joined(separator: "\n") }
        return trimmed.count > maxChars ? ("…" + suffixStr) : suffixStr
    }

    private func startShimmerIfNeeded() {
        if thinkingStartedAt == nil { thinkingStartedAt = Date() }
        guard !reduceMotion else { return }
        shimmerPhase = -0.8
        withAnimation(.linear(duration: 2.0).repeatForever(autoreverses: false)) { shimmerPhase = 1.6 }
    }

    var body: some View {
        let currentReasoningID = activeReasoningID
        let entries = expandedEntries
        VStack(alignment: .leading, spacing: 0) {
            DisclosureGroup(isExpanded: $expanded) {
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(entries) { entry in
                        switch entry {
                        case .reasoning(let part, let reasoning):
                            if let summary = reasoning.summary, !summary.isEmpty {
                                if part.partID == currentReasoningID {
                                    ChatActiveReasoningScrollView(summary: summary, isStreamingActive: isLive && reasoning.state == .running)
                                } else {
                                    DisclosureGroup {
                                        ChatBoundedReasoningScrollView(text: summary, maxHeight: 200)
                                    } label: {
                                        Text(L10n.chatThinkingProcess).font(.subheadline).foregroundStyle(.secondary)
                                    }
                                }
                            }
                        case .toolGroup(_, let stage, let items):
                            toolGroupView(stage: stage, items: items)
                        }
                    }
                }.padding(.top, 8)
            } label: {
                processHeaderLabel
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true))
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat.execution.process")

            if let summary = latestLiveThinkingSummary, !expanded {
                liveThinkingPreview(summary, dimmed: !isActivelyThinking)
                    .transition(.opacity)
            }
        }
        .animation(reduceMotion ? nil : ReasoningMotion.reveal, value: latestLiveThinkingSummary != nil && !expanded)
        .onAppear { if isActivelyThinking { startShimmerIfNeeded() } }
        .onChange(of: hasStartedText) { _, started in
            if started && expanded { withAnimation(reduceMotion ? nil : ReasoningMotion.reveal) { expanded = false } }
        }
        .onChange(of: isActivelyThinking) { wasActive, isActive in
            if isActive { startShimmerIfNeeded() }
            else if wasActive, let started = thinkingStartedAt {
                thinkingDurationSeconds = max(1, Int(round(Date().timeIntervalSince(started))))
                thinkingStartedAt = nil; shimmerPhase = -0.8
            }
        }
    }

    @ViewBuilder
    private func toolGroupView(stage: IOSExecutionStage, items: [(IOSConversationProjectionV1.Part, IOSConversationProjectionV1.ToolPart)]) -> some View {
        if stage == .compacting {
            VStack(alignment: .leading, spacing: 6) {
                ForEach(items, id: \.0.partID) { part, tool in
                    let event = events.first(where: { $0.id == tool.toolCallID }) ?? IOSConversationProjectionPresenter.toolEvent(part)
                    let detail = event?.display.nonEmpty ?? event?.text.nonEmpty
                    HStack(spacing: 8) {
                        Image(systemName: stage.iconName).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(stage.groupHeader()).font(.caption.weight(.medium)).foregroundStyle(.secondary).lineLimit(1)
                            if let detail { Text(detail).font(.caption2).foregroundStyle(.tertiary).lineLimit(2) }
                        }
                        Spacer(minLength: 4)
                    }
                    .padding(.horizontal, 10).padding(.vertical, 6)
                    .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .accessibilityIdentifier("chat.execution.compaction.row")
                }
            }.accessibilityIdentifier("chat.execution.stage.group.\(stage.rawValue)")
        } else {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Image(systemName: stage.iconName).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    Text(stage.groupHeader()).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    if items.count > 1 { Text("· \(items.count)").font(.caption2.monospacedDigit()).foregroundStyle(.tertiary) }
                    Spacer(minLength: 0)
                }
                .padding(.top, 2).accessibilityIdentifier("chat.execution.stage.group.\(stage.rawValue)")
                ForEach(items, id: \.0.partID) { part, tool in
                    if let event = events.first(where: { $0.id == tool.toolCallID }) ?? IOSConversationProjectionPresenter.toolEvent(part) {
                        HostToolEventCard(event: event, activity: activities.first { $0.spanId == tool.toolCallID },
                            canonicalTool: tool, readingExpansion: toolExpanded(part.partID),
                            technicalReadingExpansion: technicalExpanded(part.partID), readingSelection: reader(part.partID))
                    }
                }
            }
        }
    }

    private var stageHeadingText: String {
        if isActivelyThinking { return L10n.chatThinkingActive }
        if let secs = thinkingDurationSeconds, secs >= 1, !containsTools, !isLive {
            return String(format: NSLocalizedString("chat.thinking.thought_for_seconds", value: "Thought for %ds", comment: "Completed thinking duration"), secs)
        }
        return processHeading
    }

    private var processHeaderLabel: some View {
        HStack(spacing: 8) {
            if isLive {
                ProgressView().scaleEffect(0.72).tint(DesignTokens.infoColor).frame(width: 16, height: 16).accessibilityHidden(true)
            } else if containsTools {
                Image(systemName: "list.bullet").font(.footnote.weight(.medium)).foregroundStyle(.secondary).frame(width: 16, height: 16).accessibilityHidden(true)
            } else {
                Image(systemName: "sparkles").font(.footnote.weight(.medium)).foregroundStyle(.secondary).frame(width: 16, height: 16).accessibilityHidden(true)
            }
            TimelineView(.periodic(from: .now, by: isActivelyThinking ? 1.0 : 60.0)) { context in
                let stageTitle = stageHeadingText
                let liveElapsed: Int? = isActivelyThinking
                    ? max(0, Int(context.date.timeIntervalSince(thinkingStartedAt ?? context.date)))
                    : nil
                HStack(spacing: 6) {
                    Text(stageTitle).lineLimit(1).truncationMode(.tail)
                        .font(.footnote.weight(.medium).monospacedDigit())
                        .foregroundStyle(isLive ? DesignTokens.contentColor : .secondary)
                        .contentTransition(.opacity)
                        .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: stageTitle)
                        .overlay {
                            if isActivelyThinking && !reduceMotion {
                                GeometryReader { geo in
                                    LinearGradient(stops: [.init(color: .clear, location: 0), .init(color: Color.primary.opacity(0.65), location: 0.5), .init(color: .clear, location: 1)],
                                                   startPoint: .leading, endPoint: .trailing)
                                        .frame(width: geo.size.width * 0.7).offset(x: shimmerPhase * geo.size.width)
                                }.mask(Text(stageTitle).font(.footnote.weight(.medium).monospacedDigit()))
                            }
                        }
                    if let secs = liveElapsed, secs >= 1 {
                        Text(verbatim: "· \(secs)s").font(.footnote.monospacedDigit()).foregroundStyle(.tertiary).lineLimit(1)
                    }
                    if isActivelyThinking, let heading = activeThinkingHeading {
                        Text(verbatim: "· \(heading)").font(.footnote).foregroundStyle(.tertiary).lineLimit(1).truncationMode(.tail)
                    }
                }
            }
            Spacer(minLength: 4)
        }
        .frame(minHeight: 28, maxHeight: 28, alignment: .leading)
        .accessibilityIdentifier("chat.execution.process.toggle")
    }

    private func liveThinkingPreview(_ summary: String, dimmed: Bool) -> some View {
        // Slice to a bounded tail BEFORE running regexes and CoreText layout so long
        // reasoning streams never starve the main thread or trigger Jetsam OOM / watchdog.
        let tail = Self.liveReasoningTail(summary, maxChars: 1200, maxLines: 10)
        let previewText = Self.cleanLivePreview(tail)
        let needsTopMask = summary.count > 110 || previewText.split(separator: "\n", omittingEmptySubsequences: false).count > 3
        let summaryByteCount = summary.utf8.count
        return ScrollViewReader { proxy in
            ScrollView(.vertical, showsIndicators: false) {
                VStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: previewText).font(.footnote).foregroundStyle(.secondary.opacity(0.9)).lineSpacing(3)
                        .frame(maxWidth: .infinity, alignment: .leading).transaction { $0.animation = nil }
                    Color.clear.frame(height: 1).id("ios-thinking-live-bottom")
                }.padding(.top, 4).padding(.bottom, 2)
            }
            .frame(height: 74)
            .mask(LinearGradient(stops: [.init(color: Color.black.opacity(needsTopMask ? 0 : 1), location: 0), .init(color: .black, location: 0.30), .init(color: .black, location: 1)],
                                 startPoint: .top, endPoint: .bottom)
                .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: needsTopMask))
            .padding(.leading, 12)
            .overlay(alignment: .leading) { Rectangle().fill(DesignTokens.borderColor).frame(width: 2).padding(.leading, 7) }
            .padding(.top, 2).padding(.bottom, 6)
            .opacity(dimmed ? 0.55 : 1.0)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: dimmed)
            .onChange(of: summaryByteCount) { _, _ in proxy.scrollTo("ios-thinking-live-bottom", anchor: .bottom) }
            .onAppear { proxy.scrollTo("ios-thinking-live-bottom", anchor: .bottom) }
        }
        .transition(.opacity)
    }
}

enum ChatResponseStatusPolicy {
    static func terminalState(_ metadata: [String: String]) -> IOSConversationProjectionV1.MessageState? {
        guard let raw = metadata[ChatConversationSurfaceMeta.stateKey],
              let state = IOSConversationProjectionV1.MessageState(rawValue: raw),
              state == .failed || state == .cancelled else { return nil }
        return state
    }

    static func hasProcessSteps(_ message: ChatMessage) -> Bool {
        message.canonicalParts.contains { if case .reasoning = $0 { true } else if case .tool = $0 { true } else { false } }
            || !message.hostToolEvents.isEmpty || !message.liveHostToolEvents.isEmpty
            || !message.thinking.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    static func failedSummary(for message: ChatMessage) -> String {
        if let detail = message.metadata["nola.failureMessage"]?.nonEmpty { return detail }
        if hasProcessSteps(message) {
            return NSLocalizedString("chat.response.failed", value: "Response failed. Open the process for details.", comment: "Visible terminal failure")
        }
        return directFailureDetail(for: message)
            ?? NSLocalizedString("chat.response.failed_no_process", value: "Response failed.", comment: "Visible terminal failure without process details")
    }

    private static func directFailureDetail(for message: ChatMessage) -> String? {
        for part in message.canonicalParts.reversed() {
            if case .modelAttempt(let attempt) = part, let text = attempt.failure.message.nonEmpty { return text }
        }
        for key in ["nola.failureMessage", "nola.error", "error"] {
            if let text = message.metadata[key]?.nonEmpty { return text }
        }
        for part in message.canonicalParts.reversed() {
            if case .error(_, _, let code, let displayKey, _) = part {
                let localized = ChatExecutionProcessPolicy.errorTitle(displayKey: displayKey)
                if !localized.isEmpty { return localized }
                if let trimmedCode = code.nonEmpty { return trimmedCode }
            }
        }
        for part in message.canonicalParts.reversed() {
            if case .journalDetail(_, _, _, _, let content) = part, let text = content.nonEmpty { return text }
        }
        return nil
    }
}

private struct ChatReasoningScrollAtBottomObserver: ViewModifier {
    let onAtBottomChange: (Bool) -> Void
    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content.onScrollGeometryChange(for: Bool.self) { max(0, $0.contentSize.height - $0.visibleRect.maxY) <= 24 } action: { _, isAtBottom in
                onAtBottomChange(isAtBottom)
            }
        } else { content }
    }
}

private struct ChatLegacyReasoningBottomSentinel: ViewModifier {
    let cap: CGFloat; let contentHeight: CGFloat?; let onAtBottomChange: (Bool) -> Void
    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 18.0, *) { content }
        else {
            content.onGeometryChange(for: Bool.self) {
                max(0, $0.frame(in: .named("ios-live-thinking-scroll")).maxY - min(contentHeight ?? cap, cap)) <= 24
            } action: { onAtBottomChange($0) }
        }
    }
}

private struct ChatActiveReasoningScrollView: View {
    @Environment(\.colorScheme) private var colorScheme
    let summary: String; let isStreamingActive: Bool
    @State private var contentHeight: CGFloat? = nil
    @State private var followsBottom = true
    @State private var isUserScrolling = false

    private func handleAtBottomChange(_ isAtBottom: Bool) {
        let next: Bool? = isUserScrolling ? isAtBottom : (isAtBottom ? true : nil)
        if let next, followsBottom != next { followsBottom = next }
    }

    var body: some View {
        let cap: CGFloat = isStreamingActive ? 168 : 220
        ScrollViewReader { proxy in
            ScrollView(.vertical, showsIndicators: true) {
                VStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: isStreamingActive ? ChatCanonicalExecutionProcess.liveReasoningTail(summary) : summary)
                        .font(.callout).lineSpacing(isStreamingActive ? 4.5 : 3.5).foregroundStyle(.secondary)
                        .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.top, isStreamingActive ? 10 : 4).padding(.bottom, isStreamingActive ? 6 : 2)
                        .accessibilityIdentifier("chat.assistant.thinking")
                    Color.clear.frame(height: 1).id("ios-live-thinking-bottom")
                        .modifier(ChatLegacyReasoningBottomSentinel(cap: cap, contentHeight: contentHeight, onAtBottomChange: handleAtBottomChange))
                }
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: Int.self) {
                    let h = $0.size.height
                    guard h.isFinite, h >= 0 else { return 0 }
                    return Int(min(ceil(h), cap))
                } action: { h in
                    let next = CGFloat(h); if contentHeight != next { contentHeight = next }
                }
            }
            .coordinateSpace(name: "ios-live-thinking-scroll")
            .modifier(ChatReasoningScrollAtBottomObserver(onAtBottomChange: handleAtBottomChange))
            .simultaneousGesture(DragGesture(minimumDistance: 4)
                .onChanged { _ in isUserScrolling = true; followsBottom = false }
                .onEnded { _ in isUserScrolling = false })
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxHeight: min(contentHeight ?? cap, cap))
            .mask {
                LinearGradient(stops: [.init(color: isStreamingActive ? .clear : .black, location: 0), .init(color: .black, location: 0.16), .init(color: .black, location: 1)],
                               startPoint: .top, endPoint: .bottom)
            }
            .padding(.horizontal, isStreamingActive ? 12 : 0).padding(.vertical, isStreamingActive ? 4 : 0)
            .background(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .fill(DesignTokens.rowFillColor.opacity(isStreamingActive ? (colorScheme == .dark ? 0.55 : 0.72) : 0)))
            .overlay {
                RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                    .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme).opacity(isStreamingActive ? 1 : 0), lineWidth: 0.75)
            }
            .onAppear { if isStreamingActive { followsBottom = true; proxy.scrollTo("ios-live-thinking-bottom", anchor: .bottom) } }
            .onChange(of: summary.count) { _, _ in
                if isStreamingActive && followsBottom && !isUserScrolling { proxy.scrollTo("ios-live-thinking-bottom", anchor: .bottom) }
            }
        }
    }
}

private struct ChatBoundedReasoningScrollView: View {
    let text: String; let maxHeight: CGFloat
    var font: Font = .callout; var topPadding: CGFloat = 0; var disableAnimations: Bool = false
    @State private var contentHeight: CGFloat? = nil

    var body: some View {
        ScrollView(.vertical) {
            Text(verbatim: text).font(font).foregroundStyle(.secondary).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading).padding(.top, topPadding)
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: Int.self) {
                    let h = $0.size.height
                    guard h.isFinite, h >= 0 else { return 0 }
                    return Int(min(ceil(h), maxHeight))
                } action: { h in
                    let next = CGFloat(h); if contentHeight != next { contentHeight = next }
                }
                .transaction { if disableAnimations { $0.animation = nil } }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(maxHeight: min(contentHeight ?? maxHeight, maxHeight))
    }
}

enum ChatThinkingDisclosurePolicy {
    static func initialExpanded(isFinished: Bool) -> Bool { !isFinished }
    static func expandedAfterStatusChange(current: Bool, isFinished: Bool, userChangedExpansion: Bool = false) -> Bool {
        if userChangedExpansion { return current }
        return !isFinished
    }
}

struct ChatThinkingProcessView: View {
    let text: String; let isFinished: Bool; let isRetrieving: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var isExpanded: Bool
    @State private var userChangedExpansion = false

    init(text: String, isFinished: Bool, isRetrieving: Bool) {
        self.text = text; self.isFinished = isFinished; self.isRetrieving = isRetrieving
        _isExpanded = State(initialValue: ChatThinkingDisclosurePolicy.initialExpanded(isFinished: isFinished))
    }

    var body: some View {
        DisclosureGroup(isExpanded: Binding(get: { isExpanded }, set: { isExpanded = $0; userChangedExpansion = true })) {
            if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                HStack(spacing: 8) {
                    ProgressView().scaleEffect(0.65)
                    Text(L10n.chatAIThinking).font(.footnote).foregroundColor(.secondary)
                }.padding(.top, 6)
            } else {
                ChatBoundedReasoningScrollView(text: text, maxHeight: 240, font: .footnote, topPadding: 6, disableAnimations: true)
            }
        } label: {
            HStack(spacing: 7) {
                ChatThinkingStatusIcon(isFinished: isFinished)
                Text(isFinished ? L10n.chatThinkingProcess : L10n.chatThinkingActive)
                    .font(.footnote.weight(.semibold)).foregroundColor(.secondary)
                Spacer(minLength: 0)
            }.frame(minHeight: 44).contentShape(Rectangle())
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true))
        .padding(.horizontal, 12).padding(.vertical, isExpanded ? 8 : 2)
        .background(RoundedRectangle(cornerRadius: isExpanded ? 14 : 24, style: .continuous)
            .fill(isExpanded ? DesignTokens.rowFillColor : DesignTokens.rowFillColor.opacity(0.55)))
        .overlay(RoundedRectangle(cornerRadius: isExpanded ? 14 : 24, style: .continuous)
            .strokeBorder(DesignTokens.borderColor.opacity(isExpanded ? 0.8 : 0.45), lineWidth: 0.5))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.assistant.thinking")
        .animation(reduceMotion ? nil : ReasoningMotion.surface, value: isExpanded)
        .onChange(of: isFinished) { _, finished in
            let next = ChatThinkingDisclosurePolicy.expandedAfterStatusChange(
                current: isExpanded, isFinished: finished, userChangedExpansion: userChangedExpansion)
            withAnimation(reduceMotion ? nil : ReasoningMotion.reveal) { isExpanded = next }
        }
    }
}

struct ChatThinkingStatusIcon: View {
    let isFinished: Bool
    @Environment(\.scenePhase) private var scenePhase
    @State private var isVisible = false
    private var isPaused: Bool { scenePhase != .active || !isVisible }

    var body: some View {
        if isFinished {
            Image(systemName: "text.bubble").font(.caption.weight(.semibold)).foregroundStyle(.secondary).frame(width: 16, height: 16)
        } else {
            TimelineView(.animation(minimumInterval: 1.0 / 20, paused: isPaused)) { context in
                let phase = isPaused ? 1.0 : (sin(context.date.timeIntervalSinceReferenceDate * .pi / 1.2) + 1) / 2
                Circle().fill(DesignTokens.primaryColor.opacity(0.65 + phase * 0.35)).frame(width: 8, height: 8).frame(width: 16, height: 16)
            }
            .onAppear { isVisible = true }.onDisappear { isVisible = false }
        }
    }
}

struct IOSSkillSummary: View {
    let skillID, name: String
    let state: IOSConversationProjectionV1.ActivityState
    let live: Bool
    let turns, tools: UInt32
    let millis: UInt64
    let failure: String?
    @State private var showsDetails = false

    private var title: String {
        if skillID == "conduct-deep-research", name.isEmpty || name == skillID {
            return NSLocalizedString("chat.skill.deep_research", value: "Deep research", comment: "Built-in skill")
        }
        return name.isEmpty ? skillID : name
    }

    var body: some View {
        HStack(spacing: 6) {
            Label(title, systemImage: "wand.and.stars").font(.callout.weight(.medium))
            Spacer(minLength: 4)
            Text(state == .running && !live ? NSLocalizedString("activity.status.incomplete", value: "Incomplete", comment: "Skill has no terminal result") : ChatExecutionProcessPolicy.activityTitle(state))
                .font(.caption).foregroundStyle(DesignTokens.secondaryContentColor)
            Button { showsDetails = true } label: { Image(systemName: "info.circle").frame(width: 44, height: 44) }
                .buttonStyle(.plain).foregroundStyle(DesignTokens.secondaryContentColor).accessibilityLabel(Text("chat.request.diagnostic_details"))
        }
        .sheet(isPresented: $showsDetails) {
            NavigationStack {
                Form {
                    Group {
                        LabeledContent("chat.part.diagnostic.model_turns", value: String(turns))
                        LabeledContent("chat.part.diagnostic.tool_calls", value: String(tools))
                        Text(Duration.seconds(Double(millis) / 1000).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated)))
                        if let failure, !failure.isEmpty { Text(failure).foregroundStyle(DesignTokens.secondaryContentColor) }
                    }
                    .listRowBackground(DesignTokens.cardBackgroundColor).listRowSeparatorTint(DesignTokens.borderColor)
                }
                .nolaGroupedSurface().navigationTitle(title)
                .toolbar { ToolbarItem(placement: .confirmationAction) { Button("common.done") { showsDetails = false } } }
            }
            .presentationDetents([.medium, .large]).presentationDragIndicator(.visible)
        }
    }
}

private extension String {
    var nonEmpty: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

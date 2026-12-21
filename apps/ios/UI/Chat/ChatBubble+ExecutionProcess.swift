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
                        Image(systemName: icon(for: task))
                            .foregroundStyle(color(for: task))
                        Text(title(for: task))
                            .font(.subheadline.weight(.semibold))
                        Spacer(minLength: 8)
                        Text(status(for: task.state))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                    }
                    if let routingPill = task.routingPillText {
                        Text(routingPill)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1.5)
                            .background(DesignTokens.choiceFillColor, in: Capsule())
                            .overlay(
                                Capsule()
                                    .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.5)
                            )
                            .accessibilityIdentifier("ios-task-card-routing-" + task.id)
                    }
                    if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal {
                        Label(
                            stallKind.displayMessage(statusMessage: task.trimmedStatusMessage),
                            systemImage: stallKind.iconName
                        )
                        .font(.caption.weight(.medium))
                        .foregroundStyle(stallKind.tint)
                        .fixedSize(horizontal: false, vertical: true)
                    } else if let step = task.currentStep, !task.state.isTerminal {
                        Text(step)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    } else if let statusMessage = task.trimmedStatusMessage, !task.state.isTerminal {
                        Text(statusMessage)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if let progress = task.progress, !task.state.isTerminal {
                        ProgressView(value: progress)
                            .tint(color(for: task))
                    }
                    }
                    if let pending = projection.guidanceQueue(for: task.id)?.pending.last {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(NSLocalizedString(
                                "chat.task.guidance.pending",
                                value: "Guidance pending",
                                comment: "Queued task guidance status"
                            ))
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.tint)
                            Text(pending.content)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                        }
                    }
                    if controls.contains(where: { $0.taskID == task.id && $0.supportsGuidance && $0.parentRunID?.isEmpty == false }),
                       task.kind == .agent,
                       !task.state.isTerminal,
                       !task.cancelRequested {
                        HStack(spacing: 8) {
                            TextField(
                                NSLocalizedString(
                                    "chat.task.guidance.placeholder",
                                    value: "Guide this task",
                                    comment: "Task guidance input placeholder"
                                ),
                                text: guidanceBinding(for: task.id)
                            )
                            .font(.caption)
                            .nolaInputFieldSurface()
                            .submitLabel(.send)
                            .onSubmit { sendGuidance(task.id) }

                            Button {
                                sendGuidance(task.id)
                            } label: {
                                Image(systemName: "arrow.up.circle.fill")
                                    .frame(minWidth: 44, minHeight: 44)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.borderless)
                            .disabled(guidanceText(for: task.id).isEmpty)
                            .accessibilityLabel(NSLocalizedString(
                                "chat.task.guidance.send",
                                value: "Send guidance",
                                comment: "Send task guidance"
                            ))
                        }
                    }
                    HStack(spacing: 12) {
                        if task.kind == .agent, let child = task.lineage?.childSessionID,
                           !child.isEmpty, let parentConversationID,
                           let parentRunID = controls.first(where: { $0.taskID == task.id })?.parentRunID,
                           !parentRunID.isEmpty {
                            Button {
                                onOpenResult(AppleTaskChildDestination(parentConversationID: parentConversationID,
                                    parentRunID: parentRunID, taskID: task.id, childConversationID: child))
                            } label: {
                                Label(
                                    NSLocalizedString("chat.task.open_result", value: "Open result", comment: "Open Core task result"),
                                    systemImage: "arrow.up.right.square"
                                )
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                            }
                            .font(.caption.weight(.medium))
                            .accessibilityIdentifier("chat.task.openResult.\(task.id)")
                        }
                        Spacer(minLength: 0)
                        if controls.contains(where: { $0.taskID == task.id && $0.supportsCancellation && $0.parentRunID?.isEmpty == false }),
                           !task.state.isTerminal && !task.cancelRequested {
                            Button {
                                onCancel(task.id)
                            } label: {
                                Text(NSLocalizedString("chat.task.cancel", value: "Cancel", comment: "Cancel Core task"))
                                    .frame(minWidth: 44, minHeight: 44)
                                    .contentShape(Rectangle())
                            }
                            .font(.caption.weight(.medium))
                            .buttonStyle(.borderless)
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
        if let custom = task.lineage?.title?.trimmingCharacters(in: .whitespacesAndNewlines), !custom.isEmpty {
            return custom
        }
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
        if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal {
            return stallKind.iconName
        }
        if task.state == .sealed { return "archivebox" }
        if task.state == .completed { return "checkmark.circle.fill" }
        if task.state == .failed || task.state == .cancelled { return "xmark.circle.fill" }
        switch task.kind {
        case .agent: return "person.crop.circle.badge.clock"
        case .tool: return "gearshape.2"
        case .skill: return "wand.and.stars"
        case .dataRefresh: return "arrow.clockwise"
        }
    }

    private func color(for task: AgentCoreTaskHandle) -> Color {
        if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal {
            return stallKind.tint
        }
        switch task.state {
        case .sealed: return .secondary
        case .completed: return .green
        case .failed: return .red
        case .cancelled: return .secondary
        case .suspended, .retryWaiting: return .orange
        case .queued, .running, .waiting: return .accentColor
        }
    }

    private func guidanceBinding(for taskId: String) -> Binding<String> {
        Binding(
            get: { guidanceDrafts[taskId] ?? "" },
            set: { guidanceDrafts[taskId] = $0 }
        )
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
    guard owners.count == 1, let owner = owners.first,
          waitingEventIDs.contains(owner.toolCallID) else { return nil }
    return owner.toolCallID
}

/// One stable process owner preserves the journal's reasoning/tool order.
/// Approval controls deliberately remain outside this collapsible surface.
nonisolated struct IOSMessagePartReadingKey: Hashable {
    let source: String
    let conversation: String
    let message: String
    let part: String
}

/// Semantic execution stage classified strictly from concrete tool capability IDs / names.
/// Never matches user prompt text.
nonisolated enum IOSExecutionStage: String, CaseIterable, Equatable, Hashable, Sendable {
    case reading
    case searching
    case toolLookup
    case skill
    case desktop
    case editing
    case git
    case command
    case web
    case memory
    case savingMemory
    case delegating
    case compacting
    case analyzing
    case working

    static func classify(toolName: String) -> IOSExecutionStage {
        let stage = CorePresentationPolicy.toolStage(toolName)
        switch stage {
        case "building", "testing", "inspectingDevice": return .command
        default: return Self(rawValue: stage) ?? .working
        }
    }

    var iconName: String {
        switch self {
        case .reading: return "doc.text"
        case .toolLookup: return "wrench.and.screwdriver"
        case .skill: return "wand.and.stars"
        case .desktop: return "macwindow"
        case .searching: return "magnifyingglass"
        case .editing: return "pencil.line"
        case .git: return "arrow.triangle.branch"
        case .command: return "terminal"
        case .web: return "globe"
        case .memory: return "brain"
        case .savingMemory: return "bookmark"
        case .delegating: return "person.2"
        case .compacting: return "rectangle.compress.vertical"
        case .analyzing: return "sparkles"
        case .working: return "gearshape"
        }
    }

    var activeNarrativeKey: String {
        self == .analyzing ? "chat.thinking.active" : "chat.execution.stage.\(rawValue).active"
    }

    var groupHeaderKey: String {
        "chat.execution.stage.\(rawValue).group"
    }

    private var defaultActiveNarrative: String {
        switch self {
        case .reading: return "Reading files…"
        case .toolLookup: return "Finding tools…"
        case .skill: return "Loading skill…"
        case .desktop: return "Controlling desktop…"
        case .searching: return "Searching codebase…"
        case .editing: return "Editing files…"
        case .git: return "Checking Git state…"
        case .command: return "Running commands…"
        case .web: return "Searching the web…"
        case .memory: return "Checking memory…"
        case .savingMemory: return "Saving memories…"
        case .delegating: return "Coordinating sub-tasks…"
        case .compacting: return "Compacting context…"
        case .analyzing: return "Thinking"
        case .working: return "Working on step…"
        }
    }

    private var defaultGroupHeader: String {
        switch self {
        case .reading: return "Reading"
        case .toolLookup: return "Find tools"
        case .skill: return "Skills"
        case .desktop: return "Desktop actions"
        case .searching: return "Searching"
        case .editing: return "Editing"
        case .git: return "Git"
        case .command: return "Commands"
        case .web: return "Web lookup"
        case .memory: return "Memory"
        case .savingMemory: return "Save memories"
        case .delegating: return "Delegation"
        case .compacting: return "Compacted context"
        case .analyzing: return "Analysis"
        case .working: return "Actions"
        }
    }

    func activeNarrative(bundle: Bundle = .main) -> String {
        NSLocalizedString(activeNarrativeKey, bundle: bundle, value: defaultActiveNarrative, comment: "Active execution stage narrative")
    }

    func groupHeader(bundle: Bundle = .main) -> String {
        NSLocalizedString(groupHeaderKey, bundle: bundle, value: defaultGroupHeader, comment: "Expanded execution stage group header")
    }

}

enum ChatExecutionProcessPolicy {
    static func heading(live: Bool, currentTitle: String?, containsTools: Bool, hasReasoning: Bool = false) -> String {
        if live {
            if let active = currentTitle?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                return active
            }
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
        let key: String
        switch state {
        case .pending: key = "chat.host_tool.status.pending"
        case .running: key = "chat.host_tool.status.running"
        case .waitingForPermission: key = "chat.host_tool.status.permission_required"
        case .waitingForInput: key = "chat.host_tool.status.waiting_input"
        case .completed: key = "chat.host_tool.status.succeeded"
        case .sealed: key = "chat.task.state.sealed"
        case .cancelled: key = "chat.host_tool.status.cancelled"
        case .failed: key = "chat.step.failed"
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
        !parts.contains { part in
            if case .task(_, _, let existingID, _, _, _, _, _, _) = part { return existingID == taskID }
            return false
        }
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
        // A process segment stops spinning once body text follows it or every
        // activity inside it has settled, even while the overall run is wrapping up.
        guard runActive, segment.kind == .process, segments.last?.id == segment.id else {
            return false
        }
        return segment.parts.contains { part in
            switch part {
            case .reasoning(let reasoning): return !isTerminal(reasoning.state)
            case .tool: return true
            default: return false
            }
        }
    }

    static func liveReasoning(_ parts: [IOSConversationProjectionV1.Part], live: Bool) -> [IOSConversationProjectionV1.Part] {
        guard live else { return [] }
        // Identify live reasoning for activity presentation. Disclosure choices
        // remain owned by the message even when segments regroup.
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
            case .reasoning(let part, _): return "r:\(part.partID)"
            case .toolGroup(let id, _, _): return "g:\(id)"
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

    private var activeThinkingSummary: String? {
        guard isLive && !hasStartedText && activeStage == nil else { return nil }
        for part in parts.reversed() {
            if case .reasoning(let reasoning) = part,
               let summary = reasoning.summary?.trimmingCharacters(in: .whitespacesAndNewlines),
               !summary.isEmpty {
                return summary
            }
        }
        return nil
    }

    private var isActivelyThinking: Bool {
        activeThinkingSummary != nil
    }

    private static func cleanLivePreview(_ raw: String) -> String {
        raw
            .replacingOccurrences(of: #"(?m)^\s*#{1,6}\s+"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: #"\*\*(.+?)\*\*"#, with: "$1", options: .regularExpression)
            .replacingOccurrences(of: #"`([^`]+)`"#, with: "$1", options: .regularExpression)
            .replacingOccurrences(of: #"\n{3,}"#, with: "\n\n", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var activeThinkingHeading: String? {
        guard let detail = activeThinkingSummary else { return nil }
        for rawLine in detail.components(separatedBy: .newlines).reversed() {
            let line = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !line.isEmpty else { continue }
            if line.hasPrefix("**") {
                var stripped = String(line.dropFirst(2))
                if stripped.hasSuffix(":") || stripped.hasSuffix("：") {
                    stripped = String(stripped.dropLast())
                }
                if stripped.hasSuffix("**") {
                    let heading = String(stripped.dropLast(2)).trimmingCharacters(in: .whitespacesAndNewlines)
                    if heading.count >= 3 && heading.count <= 60 { return heading }
                }
            }
            if line.hasPrefix("#") {
                let heading = line.drop(while: { $0 == "#" || $0 == " " }).replacingOccurrences(of: "*", with: "").trimmingCharacters(in: .whitespacesAndNewlines)
                if heading.count >= 3 && heading.count <= 60 { return heading }
            }
        }
        return nil
    }

    private func headingText(at now: Date) -> String {
        if isActivelyThinking {
            let start = thinkingStartedAt ?? now
            let elapsed = max(0, Int(now.timeIntervalSince(start)))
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

    private var containsTools: Bool {
        parts.contains { if case .tool = $0 { true } else { false } }
    }

    private var hasReasoning: Bool {
        parts.contains { if case .reasoning = $0 { true } else { false } }
    }

    private var activeStage: IOSExecutionStage? {
        guard isLive else { return nil }
        if let activeTool = parts.last(where: { part in
            if case .tool(let tool) = part {
                return [.running, .pending].contains(tool.state)
            }
            return false
        }), case .tool(let tool) = activeTool {
            return IOSExecutionStage.classify(toolName: tool.capabilityID)
        }
        return nil
    }

    private var activeToolIntentTitle: String? {
        guard isLive else { return nil }
        guard let activeTool = parts.last(where: { part in
            if case .tool(let tool) = part {
                return [.running, .pending].contains(tool.state)
            }
            return false
        }), case .tool(let tool) = activeTool else {
            return nil
        }
        if case .object(let dict) = tool.input,
           case .string(let desc) = dict["description"] {
            let trimmed = desc.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        let title = tool.title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !title.isEmpty,
           title.caseInsensitiveCompare(tool.capabilityID) != .orderedSame {
            return title
        }
        return nil
    }

    private var processHeading: String {
        if !isLive && !hasReasoning && parts.count == 1, case .tool(let tool) = parts[0] {
            return localizedHostToolDisplayName(tool.capabilityID)
        }
        return ChatExecutionProcessPolicy.heading(
            live: isLive && !hasStartedText,
            currentTitle: activeToolIntentTitle ?? activeStage?.activeNarrative(),
            containsTools: containsTools,
            hasReasoning: hasReasoning
        )
    }

    private var expandedEntries: [ExpandedProcessEntry] {
        var result: [ExpandedProcessEntry] = []
        var pendingStage: IOSExecutionStage? = nil
        var pendingItems: [(IOSConversationProjectionV1.Part, IOSConversationProjectionV1.ToolPart)] = []

        func flushTools() {
            guard let stage = pendingStage, !pendingItems.isEmpty else { return }
            let groupID = "\(stage.rawValue):\(pendingItems.first?.0.partID ?? UUID().uuidString)"
            result.append(.toolGroup(id: groupID, stage: stage, items: pendingItems))
            pendingStage = nil
            pendingItems = []
        }

        for part in parts {
            switch part {
            case .reasoning(let reasoning):
                flushTools()
                if let summary = reasoning.summary, !summary.isEmpty {
                    result.append(.reasoning(part, reasoning))
                }
            case .tool(let tool):
                let stage = IOSExecutionStage.classify(toolName: tool.capabilityID)
                if pendingStage == stage {
                    pendingItems.append((part, tool))
                } else {
                    flushTools()
                    pendingStage = stage
                    pendingItems = [(part, tool)]
                }
            default:
                break
            }
        }
        flushTools()
        return result
    }

    private var activeReasoningID: String? {
        let reasoning = parts.filter {
            if case .reasoning(let r) = $0, !(r.summary ?? "").isEmpty { return true }
            return false
        }
        if isLive {
            return reasoning.last(where: {
                if case .reasoning(let r) = $0 { return r.state == .running }
                return false
            })?.partID ?? reasoning.last?.partID
        }
        return reasoning.count == 1 ? reasoning.first?.partID : nil
    }

    static func liveReasoningTail(_ raw: String, maxChars: Int = 1800, maxLines: Int = 14) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let suffixStr = trimmed.count > maxChars ? String(trimmed.suffix(maxChars)) : trimmed
        let lines = suffixStr.split(separator: "\n", omittingEmptySubsequences: false)
        if lines.count > maxLines {
            return "…\n" + lines.suffix(maxLines).joined(separator: "\n")
        }
        return trimmed.count > maxChars ? ("…" + suffixStr) : suffixStr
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
                            let isActiveRound = part.partID == currentReasoningID
                            if isActiveRound {
                                let isStreamingActive = isLive && reasoning.state == .running
                                ChatActiveReasoningScrollView(
                                    summary: summary,
                                    isStreamingActive: isStreamingActive
                                )
                            } else {
                                DisclosureGroup {
                                    ChatBoundedReasoningScrollView(text: summary, maxHeight: 200)
                                } label: {
                                    Label(L10n.chatThinkingProcess, systemImage: "sparkles")
                                        .font(.footnote)
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                    case .toolGroup(_, let stage, let items):
                        if stage == .compacting {
                            VStack(alignment: .leading, spacing: 6) {
                                ForEach(items, id: \.0.partID) { part, tool in
                                    let event = events.first(where: { $0.id == tool.toolCallID })
                                        ?? IOSConversationProjectionPresenter.toolEvent(part)
                                    let detail = event?.display.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                                        ?? event?.text.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                                    HStack(spacing: 8) {
                                        Image(systemName: stage.iconName)
                                            .font(.caption.weight(.medium))
                                            .foregroundStyle(.secondary)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(stage.groupHeader())
                                                .font(.caption.weight(.medium))
                                                .foregroundStyle(.secondary)
                                                .lineLimit(1)
                                            if let detail {
                                                Text(detail)
                                                    .font(.caption2)
                                                    .foregroundStyle(.tertiary)
                                                    .lineLimit(2)
                                            }
                                        }
                                        Spacer(minLength: 4)
                                    }
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
                                    .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                    .accessibilityIdentifier("chat.execution.compaction.row")
                                }
                            }
                            .accessibilityIdentifier("chat.execution.stage.group.\(stage.rawValue)")
                        } else {
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 6) {
                                    Image(systemName: stage.iconName)
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    Text(stage.groupHeader())
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    if items.count > 1 {
                                        Text("· \(items.count)")
                                            .font(.caption2.monospacedDigit())
                                            .foregroundStyle(.tertiary)
                                    }
                                    Spacer(minLength: 0)
                                }
                                .padding(.top, 2)
                                .accessibilityIdentifier("chat.execution.stage.group.\(stage.rawValue)")

                                ForEach(items, id: \.0.partID) { part, tool in
                                    if let event = events.first(where: { $0.id == tool.toolCallID })
                                        ?? IOSConversationProjectionPresenter.toolEvent(part) {
                                        HostToolEventCard(event: event,
                                            activity: activities.first { $0.spanId == tool.toolCallID }, canonicalTool: tool,
                                            readingExpansion: toolExpanded(part.partID),
                                            technicalReadingExpansion: technicalExpanded(part.partID),
                                            readingSelection: reader(part.partID))
                                    }
                                }
                            }
                        }
                    }
                }
            }.padding(.top, 8)
        } label: {
            HStack(spacing: 8) {
                Group {
                    if isLive {
                        ProgressView()
                            .scaleEffect(0.72)
                            .tint(DesignTokens.infoColor)
                            .frame(width: 16, height: 16)
                            .accessibilityHidden(true)
                    } else {
                        Image(systemName: containsTools ? "list.bullet" : "sparkles")
                            .font(.callout.weight(.medium))
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                    }
                }
                .frame(width: 16, height: 16)

                TimelineView(.periodic(from: .now, by: isActivelyThinking ? 1.0 : 60.0)) { context in
                    let labelText = headingText(at: context.date)
                    HStack(spacing: 6) {
                        Text(labelText)
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .font(.callout.weight(.medium).monospacedDigit())
                            .foregroundStyle(isLive ? DesignTokens.contentColor : .secondary)
                            .overlay {
                                if isActivelyThinking && !reduceMotion {
                                    GeometryReader { geo in
                                        LinearGradient(
                                            stops: [
                                                .init(color: .clear, location: 0.0),
                                                .init(color: Color.primary.opacity(0.65), location: 0.5),
                                                .init(color: .clear, location: 1.0),
                                            ],
                                            startPoint: .leading,
                                            endPoint: .trailing
                                        )
                                        .frame(width: geo.size.width * 0.7)
                                        .offset(x: shimmerPhase * geo.size.width)
                                    }
                                    .mask(Text(labelText).font(.callout.weight(.medium).monospacedDigit()))
                                }
                            }

                        if isActivelyThinking, let heading = activeThinkingHeading {
                            Text(verbatim: "· \(heading)")
                                .font(.footnote)
                                .foregroundStyle(.tertiary)
                                .lineLimit(1)
                                .truncationMode(.tail)
                        }
                    }
                }

                Spacer(minLength: 4)
            }
            .frame(minHeight: 28, maxHeight: 28, alignment: .leading)
            .accessibilityIdentifier("chat.execution.process.toggle")
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.execution.process")

        if let summary = activeThinkingSummary, !expanded {
            let previewText = Self.cleanLivePreview(summary)
            let needsTopMask = previewText.count > 110 || previewText.components(separatedBy: .newlines).count > 3
            ScrollViewReader { proxy in
                ScrollView(.vertical, showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 0) {
                        Text(verbatim: previewText)
                            .font(.footnote)
                            .foregroundStyle(.secondary.opacity(0.9))
                            .lineSpacing(3)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .transaction { $0.animation = nil }
                        Color.clear
                            .frame(height: 1)
                            .id("ios-thinking-live-bottom")
                    }
                    .padding(.top, 4)
                    .padding(.bottom, 2)
                }
                .frame(maxHeight: 76)
                .mask(
                    LinearGradient(
                        stops: [
                            .init(color: Color.black.opacity(needsTopMask ? 0.0 : 1.0), location: 0.0),
                            .init(color: .black, location: 0.30),
                            .init(color: .black, location: 1.0),
                        ],
                        startPoint: .top,
                        endPoint: .bottom
                    )
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: needsTopMask)
                )
                .padding(.leading, 12)
                .overlay(alignment: .leading) {
                    Rectangle()
                        .fill(DesignTokens.borderColor)
                        .frame(width: 2)
                        .padding(.leading, 7)
                }
                .padding(.top, 2)
                .padding(.bottom, 6)
                .onChange(of: summary) { _, _ in
                    proxy.scrollTo("ios-thinking-live-bottom", anchor: .bottom)
                }
                .onAppear {
                    proxy.scrollTo("ios-thinking-live-bottom", anchor: .bottom)
                }
            }
            .transition(.opacity)
        }
        }
        .onAppear {
            if isActivelyThinking {
                if thinkingStartedAt == nil { thinkingStartedAt = Date() }
                if !reduceMotion {
                    shimmerPhase = -0.8
                    withAnimation(.linear(duration: 2.0).repeatForever(autoreverses: false)) {
                        shimmerPhase = 1.6
                    }
                }
            }
        }
        .onChange(of: hasStartedText) { _, started in
            if started && expanded {
                withAnimation(reduceMotion ? nil : ReasoningMotion.reveal) {
                    expanded = false
                }
            }
        }
        .onChange(of: isActivelyThinking) { wasActive, isActive in
            if isActive {
                if thinkingStartedAt == nil { thinkingStartedAt = Date() }
                if !reduceMotion {
                    shimmerPhase = -0.8
                    withAnimation(.linear(duration: 2.0).repeatForever(autoreverses: false)) {
                        shimmerPhase = 1.6
                    }
                }
            } else if wasActive, let started = thinkingStartedAt {
                thinkingDurationSeconds = max(1, Int(round(Date().timeIntervalSince(started))))
                thinkingStartedAt = nil
                shimmerPhase = -0.8
            }
        }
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
        if message.canonicalParts.contains(where: { part in
            switch part {
            case .reasoning, .tool: return true
            default: return false
            }
        }) {
            return true
        }
        if !message.hostToolEvents.isEmpty || !message.liveHostToolEvents.isEmpty {
            return true
        }
        return !message.thinking.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    static func failedSummary(for message: ChatMessage) -> String {
        if let detail = message.metadata["nola.failureMessage"]?.trimmingCharacters(in: .whitespacesAndNewlines), !detail.isEmpty {
            return detail
        }
        if hasProcessSteps(message) {
            return NSLocalizedString(
                "chat.response.failed",
                value: "Response failed. Open the process for details.",
                comment: "Visible terminal failure"
            )
        }
        if let detail = directFailureDetail(for: message) {
            return detail
        }
        return NSLocalizedString(
            "chat.response.failed_no_process",
            value: "Response failed.",
            comment: "Visible terminal failure without process details"
        )
    }

    private static func directFailureDetail(for message: ChatMessage) -> String? {
        for part in message.canonicalParts.reversed() {
            if case .modelAttempt(let attempt) = part {
                let text = attempt.failure.message.trimmingCharacters(in: .whitespacesAndNewlines)
                if !text.isEmpty { return text }
            }
        }
        for key in ["nola.failureMessage", "nola.error", "error"] {
            if let text = message.metadata[key]?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty {
                return text
            }
        }
        for part in message.canonicalParts.reversed() {
            if case .error(_, _, let code, let displayKey, _) = part {
                let localized = ChatExecutionProcessPolicy.errorTitle(displayKey: displayKey)
                if !localized.isEmpty { return localized }
                let trimmedCode = code.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmedCode.isEmpty { return trimmedCode }
            }
        }
        for part in message.canonicalParts.reversed() {
            if case .journalDetail(_, _, _, _, let content) = part {
                let text = content.trimmingCharacters(in: .whitespacesAndNewlines)
                if !text.isEmpty { return text }
            }
        }
        return nil
    }
}

private struct ChatActiveReasoningScrollView: View {
    @Environment(\.colorScheme) private var colorScheme
    let summary: String
    let isStreamingActive: Bool
    @State private var contentHeight: CGFloat? = nil
    @State private var followsBottom = true
    @State private var isUserScrolling = false

    var body: some View {
        let cap: CGFloat = isStreamingActive ? 168 : 220
        ScrollViewReader { proxy in
            ScrollView(.vertical, showsIndicators: true) {
                VStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: isStreamingActive ? ChatCanonicalExecutionProcess.liveReasoningTail(summary) : summary)
                        .font(.callout)
                        .lineSpacing(isStreamingActive ? 4.5 : 3.5)
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.top, isStreamingActive ? 10 : 4)
                        .padding(.bottom, isStreamingActive ? 6 : 2)
                        .accessibilityIdentifier("chat.assistant.thinking")
                    Color.clear
                        .frame(height: 1)
                        .id("ios-live-thinking-bottom")
                        .onGeometryChange(for: CGFloat.self) { geometry in
                            geometry.frame(in: .named("ios-live-thinking-scroll")).maxY
                        } action: { bottomY in
                            let viewportHeight = min(contentHeight ?? cap, cap)
                            let distanceFromBottom = max(0, bottomY - viewportHeight)
                            let nextFollowsBottom: Bool?
                            if isUserScrolling {
                                nextFollowsBottom = distanceFromBottom <= 24
                            } else if distanceFromBottom <= 24 {
                                nextFollowsBottom = true
                            } else {
                                nextFollowsBottom = nil
                            }
                            if let nextFollowsBottom, followsBottom != nextFollowsBottom {
                                DispatchQueue.main.async {
                                    if followsBottom != nextFollowsBottom {
                                        followsBottom = nextFollowsBottom
                                    }
                                }
                            }
                        }
                }
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self) { geometry in
                    min(ceil(geometry.size.height), cap)
                } action: { clampedHeight in
                    if abs((contentHeight ?? -1) - clampedHeight) > 0.5 {
                        DispatchQueue.main.async {
                            if abs((contentHeight ?? -1) - clampedHeight) > 0.5 {
                                contentHeight = clampedHeight
                            }
                        }
                    }
                }
            }
            .coordinateSpace(name: "ios-live-thinking-scroll")
            .simultaneousGesture(
                DragGesture(minimumDistance: 4)
                    .onChanged { _ in
                        isUserScrolling = true
                        followsBottom = false
                    }
                    .onEnded { _ in
                        isUserScrolling = false
                    }
            )
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxHeight: min(contentHeight ?? cap, cap))
            .mask {
                LinearGradient(
                    stops: [
                        .init(color: isStreamingActive ? .clear : .black, location: 0.0),
                        .init(color: .black, location: 0.16),
                        .init(color: .black, location: 1.0),
                    ],
                    startPoint: .top,
                    endPoint: .bottom
                )
            }
            .padding(.horizontal, isStreamingActive ? 12 : 0)
            .padding(.vertical, isStreamingActive ? 4 : 0)
            .background(
                RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                    .fill(DesignTokens.rowFillColor.opacity(
                        isStreamingActive ? (colorScheme == .dark ? 0.55 : 0.72) : 0
                    ))
            )
            .overlay {
                RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                    .strokeBorder(
                        DesignTokens.hairlineBorderColor(for: colorScheme).opacity(isStreamingActive ? 1 : 0),
                        lineWidth: 0.75
                    )
            }
            .onAppear {
                if isStreamingActive {
                    followsBottom = true
                    proxy.scrollTo("ios-live-thinking-bottom", anchor: .bottom)
                }
            }
            .onChange(of: summary.count) { _, _ in
                if isStreamingActive && followsBottom && !isUserScrolling {
                    proxy.scrollTo("ios-live-thinking-bottom", anchor: .bottom)
                }
            }
        }
    }
}

private struct ChatBoundedReasoningScrollView: View {
    let text: String
    let maxHeight: CGFloat
    @State private var contentHeight: CGFloat? = nil

    var body: some View {
        ScrollView(.vertical) {
            Text(verbatim: text)
                .font(.callout)
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self) { geometry in
                    min(ceil(geometry.size.height), maxHeight)
                } action: { clampedHeight in
                    if abs((contentHeight ?? -1) - clampedHeight) > 0.5 {
                        DispatchQueue.main.async {
                            if abs((contentHeight ?? -1) - clampedHeight) > 0.5 {
                                contentHeight = clampedHeight
                            }
                        }
                    }
                }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(maxHeight: min(contentHeight ?? maxHeight, maxHeight))
    }
}

enum ChatThinkingDisclosurePolicy {
    static func initialExpanded(isFinished: Bool) -> Bool { !isFinished }

    static func expandedAfterStatusChange(current: Bool, isFinished: Bool, userChangedExpansion: Bool = false) -> Bool {
        // A new active round is visible by default, but never overrides an
        // explicit collapse. Completion preserves the reader's current choice.
        !isFinished && !userChangedExpansion ? true : current
    }
}

struct ChatThinkingProcessView: View {
    let text: String
    let isFinished: Bool
    let isRetrieving: Bool
    @State private var isExpanded: Bool
    @State private var userChangedExpansion = false
    @State private var contentHeight: CGFloat? = nil

    init(text: String, isFinished: Bool, isRetrieving: Bool) {
        self.text = text
        self.isFinished = isFinished
        self.isRetrieving = isRetrieving
        _isExpanded = State(initialValue: ChatThinkingDisclosurePolicy.initialExpanded(isFinished: isFinished))
    }

    private var title: String {
        if isFinished {
            return L10n.chatThinkingProcess
        }
        return L10n.chatThinkingActive
    }

    var body: some View {
        DisclosureGroup(isExpanded: Binding(
            get: { isExpanded },
            set: { isExpanded = $0; userChangedExpansion = true }
        )) {
            if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                HStack(spacing: 8) {
                    ProgressView()
                        .scaleEffect(0.65)
                    Text(L10n.chatAIThinking)
                        .font(.footnote)
                        .foregroundColor(.secondary)
                }
                .padding(.top, 6)
            } else {
                ScrollView(.vertical) {
                    Text(verbatim: text)
                        .font(.footnote)
                        .foregroundColor(.secondary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.top, 6)
                        .fixedSize(horizontal: false, vertical: true)
                        .onGeometryChange(for: CGFloat.self) { geometry in
                            min(ceil(geometry.size.height), 240)
                        } action: { clampedHeight in
                            if abs((contentHeight ?? -1) - clampedHeight) > 0.5 {
                                DispatchQueue.main.async {
                                    if abs((contentHeight ?? -1) - clampedHeight) > 0.5 {
                                        contentHeight = clampedHeight
                                    }
                                }
                            }
                        }
                        .transaction { transaction in
                            // Streaming reasoning should grow in place. It must not
                            // inherit the timeline's insertion/scroll animations.
                            transaction.animation = nil
                        }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: min(contentHeight ?? 240, 240))
            }
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 7) {
                    ChatThinkingStatusIcon(isFinished: isFinished)
                    Text(title)
                        .font(.footnote.weight(.semibold))
                        .foregroundColor(.secondary)
                    Spacer(minLength: 0)
                }


            }
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true))
        .padding(.horizontal, 12)
        .padding(.vertical, isExpanded ? 8 : 2)
        .background(
            RoundedRectangle(cornerRadius: isExpanded ? 14 : 24, style: .continuous)
                .fill(isExpanded ? DesignTokens.rowFillColor : DesignTokens.rowFillColor.opacity(0.55))
        )
        .overlay(
            RoundedRectangle(cornerRadius: isExpanded ? 14 : 24, style: .continuous)
                .strokeBorder(DesignTokens.borderColor.opacity(isExpanded ? 0.8 : 0.45), lineWidth: 0.5)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.assistant.thinking")
        .onChange(of: isFinished) { _, finished in
            // Completion updates the status, not the user's reading position.
            // Previously finished messages still initialize collapsed.
            isExpanded = ChatThinkingDisclosurePolicy.expandedAfterStatusChange(
                current: isExpanded, isFinished: finished, userChangedExpansion: userChangedExpansion)
        }
    }
}

struct ChatThinkingStatusIcon: View {
    let isFinished: Bool
    @Environment(\.scenePhase) private var scenePhase
    @State private var isVisible = false

    private var isPaused: Bool {
        scenePhase != .active || !isVisible
    }

    var body: some View {
        if isFinished {
            // Finished reasoning is not evidence that the task succeeded.
            Image(systemName: "text.bubble")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
                .frame(width: 16, height: 16)
        } else {
            TimelineView(.animation(minimumInterval: 1.0 / 20, paused: isPaused)) { context in
                let phase = isPaused ? 1.0 : (sin(context.date.timeIntervalSinceReferenceDate * .pi / 1.2) + 1) / 2
                Circle()
                    .fill(DesignTokens.primaryColor.opacity(0.65 + phase * 0.35))
                    .frame(width: 8, height: 8)
                    .frame(width: 16, height: 16)
            }
            .onAppear { isVisible = true }
            .onDisappear { isVisible = false }
        }
    }
}

struct IOSSkillSummary: View {
    let skillID: String
    let name: String
    let state: IOSConversationProjectionV1.ActivityState
    let live: Bool
    let turns: UInt32
    let tools: UInt32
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
            Button { showsDetails = true } label: {
                Image(systemName: "info.circle").frame(width: 44, height: 44)
            }.buttonStyle(.plain).foregroundStyle(DesignTokens.secondaryContentColor).accessibilityLabel(Text("chat.request.diagnostic_details"))
        }.sheet(isPresented: $showsDetails) {
            NavigationStack {
                Form {
                    Group {
                        LabeledContent("chat.part.diagnostic.model_turns", value: String(turns))
                        LabeledContent("chat.part.diagnostic.tool_calls", value: String(tools))
                        Text(Duration.seconds(Double(millis) / 1000).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated)))
                        if let failure, !failure.isEmpty { Text(failure).foregroundStyle(DesignTokens.secondaryContentColor) }
                    }
                    .listRowBackground(DesignTokens.cardBackgroundColor)
                    .listRowSeparatorTint(DesignTokens.borderColor)
                }
                .nolaGroupedSurface()
                .navigationTitle(title).toolbar { ToolbarItem(placement: .confirmationAction) { Button("common.done") { showsDetails = false } } }
            }.presentationDetents([.medium, .large]).presentationDragIndicator(.visible)
        }
    }
}

private extension String {
    var nonEmpty: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

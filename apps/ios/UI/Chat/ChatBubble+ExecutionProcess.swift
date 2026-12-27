// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Canonical execution process container, core task projection, thinking disclosure, and skill summary views for ChatBubble.
//
import SwiftUI
import UIKit

extension AgentCoreTaskHandle {
    func verificationTitle(locale: Locale) -> String? {
        guard let index = verifyCheckNumber, (1...16).contains(index) else { return nil }
        return AppleWorkerText(locale)("numberedCheck", ["number": String(index)])
    }
}

struct IOSCoordinatorWaitStatus: View {
    @Environment(\.locale) private var locale
    var showsHint = true

    var body: some View {
        let text = AppleWorkerText(locale)
        VStack(alignment: .leading, spacing: 4) {
            Label(text("job.waitingForCoordinator"), systemImage: "bubble.left.and.bubble.right")
                .font(.subheadline.weight(.medium))
                .foregroundStyle(DesignTokens.actionColor)
            if showsHint {
                Text(text("coordinatorHint")).font(.subheadline).foregroundStyle(DesignTokens.contentColor)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }
}

struct ChatCoreTaskProjectionView: View {
    let projection: AgentCoreTaskProjection
    let parentConversationID: String?
    var showsSummary = true
    let controls: [IOSConversationProjectionV1.TaskControlPart]
    let onOpenResult: (AppleTaskChildDestination) -> Void
    let onCancel: (String) -> Void
    let onSendGuidance: (String, String) -> Void
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var colorScheme
    @State private var guidanceDrafts: [String: String] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(projection.orderedTasks) { task in
                let waiting = task.waitingForCoordinator && !task.state.isTerminal
                VStack(alignment: .leading, spacing: 7) {
                    if showsSummary {
                        HStack(spacing: 8) {
                            Image(systemName: icon(for: task)).foregroundStyle(color(for: task))
                            Text(title(for: task)).font(.subheadline.weight(.semibold))
                            Spacer(minLength: 8)
                            if !waiting {
                                Text(status(for: task.state)).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                            }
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
                        if waiting {
                            IOSCoordinatorWaitStatus()
                        } else if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal {
                            Label(stallKind.displayMessage(statusMessage: task.trimmedStatusMessage), systemImage: stallKind.iconName)
                                .font(.caption.weight(.medium)).foregroundStyle(stallKind.tint).fixedSize(horizontal: false, vertical: true)
                        } else if let line = (task.currentStep ?? task.trimmedStatusMessage), !task.state.isTerminal {
                            Text(line).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        if let progress = task.progress, !task.state.isTerminal, !waiting {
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
        if let check = task.verificationTitle(locale: locale) { return check }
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

/// Use the journal's stage when available. Older entries only supply the capability ID.
nonisolated enum IOSExecutionStage: String, CaseIterable, Equatable, Hashable, Sendable {
    case reading, searching, toolLookup, skill, desktop, editing, git, command
    case building, testing, inspectingDevice = "inspecting_device"
    case web, memory, savingMemory, delegating, compacting, analyzing, working

    static func classify(toolName: String, executionStage: String? = nil) -> IOSExecutionStage {
        func knownStage(_ stage: String) -> Self? {
            stage == "inspectingDevice" ? .inspectingDevice : Self(rawValue: stage)
        }
        return executionStage.flatMap(knownStage) ?? knownStage(CorePresentationPolicy.toolStage(toolName)) ?? .working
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
        case .building: ("hammer", "Building project…", "Build")
        case .testing: ("checkmark.seal", "Running tests…", "Tests")
        case .inspectingDevice: ("iphone", "Inspecting device…", "Device inspection")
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
    static func isTerminal(_ state: IOSConversationProjectionV1.ActivityState) -> Bool {
        switch state { case .completed, .sealed, .cancelled, .failed: true; default: false }
    }

    static func activityTitle(_ state: IOSConversationProjectionV1.ActivityState) -> String {
        let key = switch state {
        case .pending: "chat.host_tool.status.pending"
        case .running: "chat.host_tool.status.running"
        case .waitingForPermission: "chat.host_tool.status.permission_required"
        case .waitingForInput: "activity.status.waiting_input"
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

    static func segments(_ parts: [IOSConversationProjectionV1.Part], hasToolEvents: Bool) -> [AppleMessagePartFlowSegment<IOSConversationProjectionV1.Part>] {
        var segments = AppleMessagePartFlow.segments(parts, id: \.partID, singleActivityRow: true, kind: {
            switch $0 { case .reasoning: .reasoning; case .tool: .tool; default: .content }
        })
        // The transient call and the journal's first activity can arrive in
        // either order. Keep one stable, message-local row across that change.
        if let index = segments.firstIndex(where: { $0.kind == .process }) {
            segments[index] = .init(id: "activity", kind: .process, parts: segments[index].parts)
        } else if hasToolEvents {
            segments.insert(.init(id: "activity", kind: .process, parts: []), at: 0)
        }
        return segments
    }

}

struct ChatCanonicalExecutionProcess: View {
    private enum ExpandedProcessEntry: Identifiable {
        case reasoning(IOSConversationProjectionV1.Part, IOSConversationProjectionV1.ReasoningPart)
        case tool(HostAgentToolEvent, IOSConversationProjectionV1.ToolPart?, IOSExecutionStage, groupCount: Int)
        var id: String {
            switch self {
            case .reasoning(let part, _): "r:\(part.partID)"
            case .tool(let event, _, _, _): "t:\(event.id)"
            }
        }
    }

    let parts: [IOSConversationProjectionV1.Part]
    let events: [HostAgentToolEvent]
    let activities: [AgentTraceActivity]
    let isLive: Bool
    var hasStartedText: Bool = false
    var currentToolCallID: String? = nil
    var additionalReasoning = ""
    var hasPendingUserQuestion = false
    var hasPendingPermission = false
    @Binding var expanded: Bool
    let toolExpanded: (String) -> Binding<Bool>
    let technicalExpanded: (String) -> Binding<Bool>
    let reader: (String) -> Binding<HostToolTextSnapshot?>
    @State private var thinkingStartedAt: Date?
    @State private var thinkingDurationSeconds: Int?
    private var latestLiveThinkingSummary: String? {
        // Keep the collapsed row at one stable height through tool updates.
        guard isLive, !hasStartedText, events.isEmpty else { return nil }
        for case .reasoning(let reasoning) in parts.reversed() where reasoning.state == .running {
            if let summary = reasoning.summary, !summary.isEmpty { return summary }
        }
        return nil
    }

    private var isActivelyThinking: Bool { latestLiveThinkingSummary != nil }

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

    // One keyed list for both streaming calls and their journal parts. A
    // stage refinement or another call must not reset the open payload tab.
    private var expandedEntries: [ExpandedProcessEntry] {
        var remaining = Dictionary(events.map { ($0.id, $0) }, uniquingKeysWith: { _, newer in newer })
        var result: [ExpandedProcessEntry] = []
        var pendingStage: IOSExecutionStage?
        var pending: [(HostAgentToolEvent, IOSConversationProjectionV1.ToolPart?)] = []
        func flushTools() {
            guard let stage = pendingStage else { return }
            for (index, item) in pending.enumerated() {
                result.append(.tool(item.0, item.1, stage, groupCount: index == 0 ? pending.count : 0))
            }
            pending.removeAll(keepingCapacity: true)
            pendingStage = nil
        }
        func append(_ event: HostAgentToolEvent, tool: IOSConversationProjectionV1.ToolPart? = nil) {
            let stage = IOSExecutionStage.classify(toolName: event.name, executionStage: tool?.executionStage)
            if pendingStage != stage { flushTools(); pendingStage = stage }
            pending.append((event, tool))
        }
        for part in parts {
            switch part {
            case .reasoning(let reasoning):
                guard let summary = reasoning.summary, !summary.isEmpty else { continue }
                flushTools()
                result.append(.reasoning(part, reasoning))
            case .tool(let tool):
                append(remaining.removeValue(forKey: tool.toolCallID) ?? IOSConversationProjectionPresenter.toolEvent(from: tool), tool: tool)
            default: break
            }
        }
        for event in events where !remaining.isEmpty {
            if let latest = remaining.removeValue(forKey: event.id) { append(latest) }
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
        let tail = raw.suffix(maxChars)
        let suffixStr = tail.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !suffixStr.isEmpty else { return "" }
        let lines = suffixStr.split(separator: "\n", omittingEmptySubsequences: false)
        if lines.count > maxLines { return "…\n" + lines.suffix(maxLines).joined(separator: "\n") }
        return tail.startIndex != raw.startIndex ? ("…" + suffixStr) : suffixStr
    }

    @ViewBuilder private var expandedActivity: some View {
        let currentReasoningID = activeReasoningID
        let byID = Dictionary(activities.map { ($0.spanId, $0) }, uniquingKeysWith: { _, newer in newer })
        VStack(alignment: .leading, spacing: 10) {
            if !additionalReasoning.isEmpty {
                ChatBoundedReasoningScrollView(text: additionalReasoning, maxHeight: 200)
            }
            ForEach(expandedEntries) { entry in
                switch entry {
                case .reasoning(let part, let reasoning):
                    if let summary = reasoning.summary, !summary.isEmpty {
                        if part.partID == currentReasoningID {
                            ChatActiveReasoningScrollView(summary: summary, isStreamingActive: isLive && reasoning.state == .running)
                        } else {
                            DisclosureGroup {
                                ChatBoundedReasoningScrollView(text: summary, maxHeight: 200)
                            } label: {
                                Text(L10n.chatThinkingProcess).font(.subheadline).foregroundStyle(.primary)
                            }
                            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                        }
                    }
                case .tool(let event, let tool, let stage, let count):
                    toolRow(event, tool: tool, activity: byID[event.id], stage: stage, groupCount: count)
                }
            }
        }
        .padding(.top, 6)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            DisclosureGroup(isExpanded: $expanded) {
                expandedActivity
            } label: {
                if events.isEmpty {
                    thinkingHeader
                } else {
                    HostToolActivityHeader(events: events, parts: parts, currentToolCallID: currentToolCallID,
                        hasPendingUserQuestion: hasPendingUserQuestion, hasPendingPermission: hasPendingPermission,
                        isLive: isLive)
                }
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true, toggleIdentifier: "chat.execution.process.toggle", showsChevron: events.isEmpty))
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat.execution.process")

            if let summary = latestLiveThinkingSummary, !expanded {
                liveThinkingPreview(summary)
            }
        }
        .onChange(of: expanded && events.count == 1 ? events.first?.id : nil, initial: true) { _, singleID in
            // The only call opens with the activity. If another call arrives,
            // the first is still the one the reader deliberately opened.
            if let singleID, !toolExpanded(singleID).wrappedValue {
                toolExpanded(singleID).wrappedValue = true
            }
        }
        .onChange(of: isActivelyThinking, initial: true) { _, active in
            if active { thinkingStartedAt = Date() }
            else if let started = thinkingStartedAt {
                thinkingDurationSeconds = max(1, Int(round(Date().timeIntervalSince(started))))
                thinkingStartedAt = nil
            }
        }
    }

    @ViewBuilder
    private func toolRow(
        _ event: HostAgentToolEvent, tool: IOSConversationProjectionV1.ToolPart?, activity: AgentTraceActivity?,
        stage: IOSExecutionStage, groupCount: Int
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if groupCount > 1 {
                HStack(spacing: 6) {
                    Image(systemName: stage.iconName)
                    Text(stage.groupHeader())
                    Text(groupCount, format: .number).monospacedDigit()
                    Spacer(minLength: 0)
                }
                .font(.footnote.weight(.medium)).foregroundStyle(.secondary)
                .padding(.top, 2).accessibilityIdentifier("chat.execution.stage.group.\(stage.rawValue)")
            }
            HostToolEventCard(event: event, activity: activity, canonicalTool: tool,
                hasPendingUserQuestion: hasPendingUserQuestion, isLive: isLive, showsOwnHeader: events.count != 1,
                readingExpansion: toolExpanded(event.id), technicalReadingExpansion: technicalExpanded(event.id),
                readingSelection: tool.map { reader($0.partID) })
        }
    }

    private var thinkingHeader: some View {
        HStack(spacing: 8) {
            Image(systemName: "sparkles").font(.footnote.weight(.medium)).accessibilityHidden(true)
            if isActivelyThinking, let started = thinkingStartedAt {
                TimelineView(.periodic(from: started, by: 1)) { context in
                    let seconds = max(0, Int(context.date.timeIntervalSince(started)))
                    Text(seconds > 0 ? String(format: String(localized: "chat.thinking.live_seconds"), seconds) : L10n.chatThinkingActive)
                }
            } else if let seconds = thinkingDurationSeconds, !isLive || hasStartedText {
                Text(String(format: String(localized: "chat.thinking.thought_for_seconds"), seconds))
            } else {
                Text(isActivelyThinking ? L10n.chatThinkingActive : L10n.chatThinkingProcess)
            }
            Spacer(minLength: 0)
        }
        .font(.subheadline.weight(.medium).monospacedDigit())
        .foregroundStyle(isActivelyThinking ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
        .transaction { $0.animation = nil }
    }

    private func liveThinkingPreview(_ summary: String) -> some View {
        // Slice to a bounded tail BEFORE running regexes and CoreText layout so long
        // reasoning streams never starve the main thread or trigger Jetsam OOM / watchdog.
        let tail = Self.liveReasoningTail(summary, maxChars: 1200, maxLines: 10)
        let previewText = Self.cleanLivePreview(tail)
        let needsTopMask = summary.utf8.count > 110 || previewText.split(separator: "\n", omittingEmptySubsequences: false).count > 3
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
                .animation(.easeOut(duration: 0.2), value: needsTopMask))
            .padding(.leading, 12)
            .overlay(alignment: .leading) { Rectangle().fill(DesignTokens.borderColor).frame(width: 2).padding(.leading, 7) }
            .padding(.top, 2).padding(.bottom, 6)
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
        if !message.hostToolEvents.isEmpty || !message.thinking.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return true
        }
        return message.canonicalParts.contains {
            if case .reasoning(let reasoning) = $0 { return !(reasoning.summary ?? "").isEmpty }
            return false
        }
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
        .animation(ReasoningMotion.surface, value: isExpanded)
        .onChange(of: isFinished) { _, finished in
            let next = ChatThinkingDisclosurePolicy.expandedAfterStatusChange(
                current: isExpanded, isFinished: finished, userChangedExpansion: userChangedExpansion)
            withAnimation(ReasoningMotion.reveal) { isExpanded = next }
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

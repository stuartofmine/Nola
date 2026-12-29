// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Canonical execution process container, core task projection, thinking disclosure, and skill summary views for ChatBubble.
//
import SwiftUI
import UIKit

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
                        AppleTaskAssignmentLabel(detail: task.assignmentDetail(locale: locale))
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
                                Image(systemName: "arrow.up.circle.fill").nolaTouchTarget()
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
                                    .nolaTouchTarget()
                            }
                            .font(.caption.weight(.medium)).accessibilityIdentifier("chat.task.openResult.\(task.id)")
                        }
                        Spacer(minLength: 0)
                        if controls.contains(where: { $0.taskID == task.id && $0.supportsCancellation && $0.parentRunID?.isEmpty == false }),
                           !task.state.isTerminal && !task.cancelRequested {
                            Button { onCancel(task.id) } label: {
                                Text(NSLocalizedString("chat.task.cancel", value: "Cancel", comment: "Cancel Core task"))
                                    .nolaTouchTarget()
                            }
                            .font(.caption.weight(.medium)).buttonStyle(.borderless)
                        }
                    }
                }
                .padding(11)
                .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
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

    static func segments(_ parts: [IOSConversationProjectionV1.Part], progressIDs: Set<String> = [],
                         needsActivity: Bool) -> [AppleMessagePartFlowSegment<IOSConversationProjectionV1.Part>] {
        var segments = AppleMessagePartFlow.segments(parts, id: \.partID, singleActivityRow: true, kind: {
            switch $0 {
            case .reasoning: .reasoning
            case .tool: .tool
            case .text(let text) where progressIDs.contains(text.partID): .progress
            default: .content
            }
        })
        // The transient call and the journal's first activity can arrive in
        // either order. Keep one stable, message-local row across that change.
        if let index = segments.firstIndex(where: { $0.kind == .process }) {
            segments[index] = .init(id: "activity", kind: .process, parts: segments[index].parts)
        } else if needsActivity {
            segments.insert(.init(id: "activity", kind: .process, parts: []), at: 0)
        }
        return segments
    }

}

struct ChatCanonicalExecutionProcess: View {
    private enum ExpandedProcessEntry: Identifiable {
        case progress(id: String, text: String)
        case reasoning(IOSConversationProjectionV1.Part, IOSConversationProjectionV1.ReasoningPart)
        case tool(HostAgentToolEvent, IOSConversationProjectionV1.ToolPart?, IOSExecutionStage, groupCount: Int)
        var id: String {
            switch self {
            case .progress(let id, _): "p:\(id)"
            case .reasoning(let part, _): "r:\(part.partID)"
            case .tool(let event, _, _, _): "t:\(event.id)"
            }
        }
    }

    let parts: [IOSConversationProjectionV1.Part]
    let events: [HostAgentToolEvent]
    let activities: [AgentTraceActivity]
    let isLive: Bool
    var activity: CorePresentationPolicy.ReplyActivity = .settled
    var currentToolCallID: String? = nil
    var additionalReasoning = ""
    var progressText = ""
    var previewOnly = false
    var activeReasoning: String?
    var activityTitle: String?
    var hasPendingUserQuestion = false
    var hasPendingPermission = false
    @Binding var expanded: Bool
    let toolExpanded: (String) -> Binding<Bool>
    let technicalExpanded: (String) -> Binding<Bool>
    let reader: (String) -> Binding<HostToolTextSnapshot?>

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
            case .text(let text):
                guard text.isDisclosed else { continue }
                flushTools()
                result.append(.progress(id: text.partID, text: text.markdown))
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

    private var latestReasoning: IOSConversationProjectionV1.ReasoningPart? {
        var latest: IOSConversationProjectionV1.ReasoningPart?
        for case .reasoning(let part) in parts.reversed() where part.summary?.isEmpty == false {
            if part.state == .running { return part }
            if latest == nil { latest = part }
        }
        return latest
    }

    private func progress(_ text: String) -> some View {
        Text(verbatim: text).font(.callout).foregroundStyle(.primary)
            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("chat.execution.progress")
    }

    private func reasoningText(_ summary: String, live: Bool) -> some View {
        IOSActivityDetail(followsStreaming: live) {
            Text(verbatim: summary).font(.callout).foregroundStyle(.secondary)
                .textSelection(.enabled)
                .accessibilityIdentifier("chat.assistant.thinking")
        }
    }

    @ViewBuilder private var expandedActivity: some View {
        let currentReasoningID = latestReasoning?.partID
        let byID = Dictionary(activities.map { ($0.spanId, $0) }, uniquingKeysWith: { _, newer in newer })
        VStack(alignment: .leading, spacing: 10) {
            if !additionalReasoning.isEmpty {
                reasoningText(additionalReasoning, live: activity == .thinking)
            }
            if !progressText.isEmpty { progress(progressText) }
            ForEach(expandedEntries) { entry in
                switch entry {
                case .progress(_, let text): progress(text)
                case .reasoning(let part, let reasoning):
                    if let summary = reasoning.summary, !summary.isEmpty {
                        if part.partID == currentReasoningID {
                            reasoningText(summary, live: activity == .thinking && reasoning.state == .running)
                        } else {
                            DisclosureGroup {
                                reasoningText(summary, live: false)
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
            if activity == .waiting {
                // Initial wait activity badge is shown on the assistant header row directly above the bubble.
                EmptyView()
            } else if let activityTitle, parts.isEmpty && events.isEmpty && additionalReasoning.isEmpty && progressText.isEmpty {
                AppleReplyActivityTitle(activityTitle, active: true)
                    .font(.subheadline.weight(.medium))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityIdentifier("chat.assistant.phase")
                    .transition(ReasoningMotion.answer)
            } else {
                DisclosureGroup(isExpanded: $expanded) {
                    if previewOnly {
                        liveCompactPreview
                    } else {
                        expandedActivity
                    }
                } label: {
                    HostToolActivityHeader(events: events, parts: parts, currentToolCallID: currentToolCallID,
                        hasPendingUserQuestion: hasPendingUserQuestion, hasPendingPermission: hasPendingPermission,
                        isLive: isLive, activity: activity, activityTitle: activityTitle)
                }
                .disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true, toggleIdentifier: "chat.execution.process.toggle",
                                                             showsChevron: true, horizontalInset: 0))
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("chat.execution.process")
                .transition(ReasoningMotion.answer)
            }
        }
        .animation(isLive ? ReasoningMotion.handoff : nil, value: activity == .waiting)
        .onChange(of: expanded && !previewOnly && events.count == 1 ? events.first?.id : nil, initial: true) { _, singleID in
            // The only call opens with the activity. If another call arrives,
            // the first is still the one the reader deliberately opened.
            if let singleID, !toolExpanded(singleID).wrappedValue {
                toolExpanded(singleID).wrappedValue = true
            }
        }
    }

    @ViewBuilder
    private var liveCompactPreview: some View {
        let recentEvents = Array(events.suffix(6))
        let summary = activeReasoning ?? latestReasoning?.summary ?? additionalReasoning
        let showReasoning = !summary.isEmpty && (activity == .thinking || recentEvents.isEmpty)
        VStack(alignment: .leading, spacing: 6) {
            if !recentEvents.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(recentEvents) { event in
                        IOSCompactLiveToolRow(event: event)
                    }
                }
            }
            if showReasoning {
                reasoningText(summary, live: activity == .thinking)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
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

/// A short detail uses its own typeset height. For long details the chat
/// viewport, not the device or the number of lines, sets the reading area.
struct IOSActivityDetail<Content: View>: View {
    var followsStreaming = false
    @ViewBuilder var content: () -> Content
    @State private var contentHeight: CGFloat?
    @State private var followsBottom = true
    @State private var atBottom = true
    @GestureState private var dragging = false

    var body: some View {
        let lineHeight = UIFont.preferredFont(forTextStyle: .callout).lineHeight
        ScrollViewReader { proxy in
            ScrollView(.vertical) {
                content()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .id("detail")
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                        if height.isFinite { contentHeight = height }
                    }
                    .onGeometryChange(for: Bool.self) { geometry in
                        guard let viewport = geometry.bounds(of: .scrollView) else { return true }
                        return geometry.size.height - viewport.maxY <= lineHeight
                    } action: { visible in
                        atBottom = visible
                        if visible { followsBottom = true }
                    }
            }
            .scrollBounceBehavior(.basedOnSize)
            .containerRelativeFrame(.vertical, alignment: .top) { viewport, _ in
                min(contentHeight ?? lineHeight, max(lineHeight, viewport * NolaReplyMotion.detailFraction))
            }
            .simultaneousGesture(DragGesture().updating($dragging) { _, state, _ in state = true })
            .onChange(of: dragging) { _, active in
                if !active { followsBottom = atBottom }
            }
            // Scroll only when a wrapped line changes the layout. A token
            // appended on the same line leaves the reader's position alone.
            .onChange(of: contentHeight) { _, _ in
                if followsStreaming && followsBottom && !dragging { proxy.scrollTo("detail", anchor: .bottom) }
            }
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
            Button { showsDetails = true } label: { Image(systemName: "info.circle").nolaTouchTarget() }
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

/// Compact fixed-height LLM activity badge placed directly on the assistant
/// header row above the reply bubble (matching macOS `MacAssistantHeaderActivityBadge`).
struct IOSAssistantHeaderActivityBadge: View {
    let hasResponseText: Bool
    var compactDotOnly = false
    @Environment(\.scenePhase) private var scenePhase

    private var statusTitle: String {
        hasResponseText
            ? NSLocalizedString("chat.activity.responding", value: "Responding", comment: "Assistant streaming reply")
            : NSLocalizedString("chat.activity.thinking", value: "Thinking", comment: "Assistant thinking")
    }

    private var breathingDot: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 20, paused: scenePhase != .active)) { context in
            let phase = scenePhase == .active
                ? (sin(context.date.timeIntervalSinceReferenceDate * .pi / 1.2) + 1) / 2
                : 1.0
            Circle()
                .fill(Color.accentColor)
                .opacity(0.65 + 0.35 * phase)
                .frame(width: 6, height: 6)
        }
        .frame(width: 12, height: 12)
        .accessibilityHidden(true)
    }

    var body: some View {
        Group {
            if compactDotOnly {
                breathingDot
                    .frame(height: 20)
            } else {
                HStack(spacing: 5) {
                    breathingDot
                    AppleReplyActivityText(text: Text(verbatim: statusTitle), active: true)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 2)
                .frame(height: 20)
                .background(Color.accentColor.opacity(0.08), in: Capsule())
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(statusTitle)
        .accessibilityIdentifier("chat.assistant.processing")
        .transition(.opacity)
    }
}

/// Compact single-line live tool status row shown inside the pre-answer process
/// drawer so parallel and sequential tool runs stay steadily visible.
struct IOSCompactLiveToolRow: View {
    let event: HostAgentToolEvent
    @Environment(\.scenePhase) private var scenePhase

    private var isRunning: Bool { event.status == .running }

    private var displayTitle: String {
        let trimmedDisplay = event.display.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedDisplay.isEmpty { return trimmedDisplay }
        return event.name
    }

    private var targetText: String? {
        let trimmed = event.argsPreview.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !displayTitle.localizedCaseInsensitiveContains(trimmed) else { return nil }
        return trimmed
    }

    var body: some View {
        HStack(spacing: 6) {
            Group {
                if isRunning {
                    TimelineView(.animation(minimumInterval: 1.0 / 20, paused: scenePhase != .active)) { context in
                        let phase = scenePhase == .active
                            ? (sin(context.date.timeIntervalSinceReferenceDate * .pi / 1.2) + 1) / 2
                            : 1.0
                        Circle()
                            .fill(Color.accentColor)
                            .opacity(0.65 + 0.35 * phase)
                            .frame(width: 6, height: 6)
                    }
                } else if event.status == .failed {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(DesignTokens.dangerColor)
                } else if event.status == .cancelled {
                    Image(systemName: "stop.circle")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                } else if event.status == .permissionRequired {
                    Image(systemName: "hand.raised.fill")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(DesignTokens.warningColor)
                } else {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(DesignTokens.successColor.opacity(0.85))
                }
            }
            .frame(width: 14, height: 14)
            .accessibilityHidden(true)

            Text(verbatim: displayTitle)
                .font(.caption.weight(isRunning ? .medium : .regular))
                .foregroundStyle(isRunning ? .primary : .secondary)
                .lineLimit(1)
                .truncationMode(.tail)

            if let targetText {
                Text(verbatim: targetText)
                    .font(.caption2.monospaced())
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            Spacer(minLength: 0)
        }
        .frame(minHeight: 20, alignment: .leading)
        .transition(.opacity)
    }
}

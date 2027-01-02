// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: The steps of a reply: its calls, its thoughts, and how it ended.
//
import SwiftUI
import UIKit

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

    private var meta: (active: String, group: String) {
        switch self {
        case .reading: ("Reading files…", "Reading")
        case .toolLookup: ("Finding tools…", "Find tools")
        case .skill: ("Loading skill…", "Skills")
        case .desktop: ("Controlling desktop…", "Desktop actions")
        case .searching: ("Searching codebase…", "Searching")
        case .editing: ("Editing files…", "Editing")
        case .git: ("Checking Git state…", "Git")
        case .command: ("Running commands…", "Commands")
        case .building: ("Building project…", "Build")
        case .testing: ("Running tests…", "Tests")
        case .inspectingDevice: ("Inspecting device…", "Device inspection")
        case .web: ("Searching the web…", "Web lookup")
        case .memory: ("Checking memory…", "Memory")
        case .savingMemory: ("Saving memories…", "Save memories")
        case .delegating: ("Coordinating sub-tasks…", "Delegation")
        case .compacting: ("Compacting context…", "Compacted context")
        case .analyzing: ("Thinking", "Analysis")
        case .working: ("Working on step…", "Actions")
        }
    }

    var activeNarrativeKey: String { self == .analyzing ? "chat.thinking.active" : "chat.execution.stage.\(rawValue).active" }
    var groupHeaderKey: String { "chat.execution.stage.\(rawValue).group" }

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
        case tool(HostAgentToolEvent, IOSConversationProjectionV1.ToolPart?)
        var id: String {
            switch self {
            case .progress(let id, _): "p:\(id)"
            case .reasoning(let part, _): "r:\(part.partID)"
            case .tool(let event, _): "t:\(event.id)"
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

    // One keyed list for both streaming calls and their journal parts, in the
    // order in which Core sent them. Another call must not reset the open payload tab.
    private var expandedEntries: [ExpandedProcessEntry] {
        var remaining = Dictionary(events.map { ($0.id, $0) }, uniquingKeysWith: { _, newer in newer })
        var result: [ExpandedProcessEntry] = []
        for part in parts {
            switch part {
            case .text(let text):
                if text.isDisclosed { result.append(.progress(id: text.partID, text: text.markdown)) }
            case .reasoning(let reasoning):
                if reasoning.summary?.isEmpty == false { result.append(.reasoning(part, reasoning)) }
            case .tool(let tool):
                result.append(.tool(remaining.removeValue(forKey: tool.toolCallID) ?? IOSConversationProjectionPresenter.toolEvent(from: tool), tool))
            default: break
            }
        }
        for event in events where !remaining.isEmpty {
            if let latest = remaining.removeValue(forKey: event.id) { result.append(.tool(latest, nil)) }
        }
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
        Text(verbatim: text.trimmingCharacters(in: .whitespacesAndNewlines)).font(.callout).foregroundStyle(.primary)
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

    /// A thought among the steps. The side line sets it apart from what was said.
    private func thought(_ summary: String, live: Bool) -> some View {
        reasoningText(summary, live: live)
            .padding(.leading, 12)
            .overlay(alignment: .leading) { Capsule().fill(.quaternary).frame(width: 2) }
    }

    @ViewBuilder private var expandedActivity: some View {
        let currentReasoningID = latestReasoning?.partID
        let byID = Dictionary(activities.map { ($0.spanId, $0) }, uniquingKeysWith: { _, newer in newer })
        VStack(alignment: .leading, spacing: 10) {
            if !additionalReasoning.isEmpty {
                thought(additionalReasoning, live: activity == .thinking)
            }
            if !progressText.isEmpty { progress(progressText) }
            ForEach(expandedEntries) { entry in
                switch entry {
                case .progress(_, let text): progress(text)
                case .reasoning(let part, let reasoning):
                    thought(reasoning.summary ?? "", live: activity == .thinking && reasoning.state == .running && part.partID == currentReasoningID)
                case .tool(let event, let tool):
                    HostToolEventCard(event: event, activity: byID[event.id], canonicalTool: tool,
                        hasPendingUserQuestion: hasPendingUserQuestion, isLive: isLive, showsOwnHeader: events.count != 1,
                        readingExpansion: toolExpanded(event.id), technicalReadingExpansion: technicalExpanded(event.id),
                        readingSelection: tool.map { reader($0.partID) })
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
        VStack(alignment: .leading, spacing: 6) {
            if !recentEvents.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(recentEvents) { event in
                        IOSCompactLiveToolRow(event: event)
                    }
                }
            }
            // The latest thoughts stay while the tool they led to runs.
            if !summary.isEmpty {
                reasoningText(summary, live: activity == .thinking)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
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
    var modelRetry: String? = nil
    var compactDotOnly = false
    @Environment(\.scenePhase) private var scenePhase

    private var statusTitle: String {
        if let modelRetry { return modelRetry }
        return hasResponseText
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
        AppleToolDisplayName.localizedActionTitle(event.display.isEmpty ? event.name : event.display, capabilityID: event.name)
    }

    private var targetText: String? {
        let trimmed = event.argsPreview.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.hasPrefix("{"), !displayTitle.localizedCaseInsensitiveContains(trimmed) else { return nil }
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

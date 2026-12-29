// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Presents the ordered reasoning and tool activity for one macOS assistant turn.

import SwiftUI

struct MacThinkingProcessRow: View {
    let traces: [MacAssistantTrace]
    let delivery: MacChatMessage.DeliveryState?
    var answerFollows = false
    @State private var historyEndID: UUID?

    private struct StageTimelineSection: Identifiable {
        let id: String
        let stage: MacExecutionStage?
        let groups: [MacAssistantTraceGroup]
        var toolCount: Int { groups.reduce(0) { $0 + ($1.isToolGroup ? $1.traces.count : 0) } }
    }

    private var tracePage: MacAssistantTraceTimelinePolicy.Page {
        MacAssistantTraceTimelinePolicy.page(traces, endingAt: historyEndID)
    }
    private var displayedTraceGroups: [MacAssistantTraceGroup] {
        MacAssistantTraceTimelinePolicy.groupedDetailTraces(tracePage.traces)
    }

    private var stagedTimelineSections: [StageTimelineSection] {
        var sections: [StageTimelineSection] = [], currentStage: MacExecutionStage?, currentGroups: [MacAssistantTraceGroup] = []
        func flush() {
            guard !currentGroups.isEmpty else { return }
            sections.append(StageTimelineSection(id: "\(currentStage?.rawValue ?? "non-tool")-\(currentGroups[0].id)", stage: currentStage, groups: currentGroups))
            currentStage = nil; currentGroups.removeAll(keepingCapacity: true)
        }
        for group in displayedTraceGroups {
            if group.isToolGroup {
                let stage = MacExecutionStage.from(capabilityID: group.representative.capabilityID)
                if currentStage == stage { currentGroups.append(group) } else { flush(); currentStage = stage; currentGroups = [group] }
            } else {
                flush()
                sections.append(StageTimelineSection(id: "step-\(group.id)", stage: nil, groups: [group]))
            }
        }
        flush()
        return sections
    }

    var body: some View {
        MacJournalProcessView(partIDs: traces.map { $0.externalID ?? $0.id.uuidString },
                              summary: .init(traces: traces, answerFollows: answerFollows), delivery: delivery, answered: answerFollows) { previewOnly in
            if previewOnly {
                liveCompactPreview
            } else { history }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private var liveCompactPreview: some View {
        let toolTraces = traces.filter { $0.kind == .tool }
        let latestThinking = traces.last(where: { $0.kind == .thinking && !$0.detail.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })
        let hasActiveThinking = latestThinking?.state.isTerminal == false

        VStack(alignment: .leading, spacing: 6) {
            if !toolTraces.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(Array(toolTraces.suffix(6))) { trace in
                        let stage = MacExecutionStage.from(capabilityID: trace.capabilityID)
                        let specific = AppleToolDisplayName.isCommand(trace.capabilityID)
                            ? nil
                            : MacExecutionStage.concreteToolHeading(title: trace.title, capabilityID: trace.capabilityID)
                        let label = specific.map { AppleToolDisplayName.localizedActionTitle($0, capabilityID: trace.capabilityID) }
                            ?? (trace.state == .running ? stage.runningNarrative : stage.groupTitle)
                        let target: String? = if AppleToolDisplayName.isCommand(trace.capabilityID) {
                            AppleToolDisplayName.commandPreview(capabilityID: trace.capabilityID, arguments: trace.arguments)
                        } else {
                            MacExecutionStage.conciseTarget(from: trace.affectedFiles?.first).flatMap {
                                label.localizedCaseInsensitiveContains($0) ? nil : $0
                            }
                        }
                        MacCompactLiveToolRow(title: label, target: target, state: trace.state.rawValue)
                    }
                }
            }
            if let latestThinking, (hasActiveThinking || toolTraces.isEmpty) {
                MacLiveStreamingReasoningText(
                    text: latestThinking.detail,
                    isStreaming: !latestThinking.state.isTerminal && delivery == .running
                )
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var history: some View {
        VStack(alignment: .leading, spacing: 8) {
            if tracePage.earlierEndID != nil || tracePage.isHistory {
                HStack {
                    if let earlierEndID = tracePage.earlierEndID {
                        Button(String(localized: "Earlier activity", table: "Chat")) { historyEndID = earlierEndID }
                    }
                    Spacer()
                    if tracePage.isHistory {
                        if let newerEndID = tracePage.newerEndID {
                            Button(String(localized: "Newer activity", table: "Chat")) { historyEndID = newerEndID }
                        }
                        Button(String(localized: "Latest activity", table: "Chat")) { historyEndID = nil }
                    }
                }.buttonStyle(MacActionButtonStyle()).font(.system(size: 11)).foregroundStyle(.secondary)
            }
            ForEach(stagedTimelineSections) { section in
                if let stage = section.stage, section.toolCount >= 2 {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 6) {
                            Image(systemName: stage.symbolName).font(.system(size: 10, weight: .semibold)).foregroundStyle(.tertiary)
                            Text(verbatim: "\(stage.groupTitle) · \(section.toolCount)").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(.tertiary)
                        }.padding(.top, 2)
                        ForEach(section.groups) { MacGroupedToolTraceRow(group: $0) }
                    }
                } else {
                    ForEach(section.groups) { group in
                        if group.isToolGroup { MacGroupedToolTraceRow(group: group) }
                        else { thinkingStepView(trace: group.representative) }
                    }
                }
            }
        }.padding(.leading, 6)
    }

    @ViewBuilder
    private func thinkingStepView(trace: MacAssistantTrace) -> some View {
        if trace.kind == .status, trace.state == .failed {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(MacDesignColor.danger).padding(.top, 1)
                VStack(alignment: .leading, spacing: 3) {
                    Text(trace.title).font(.system(size: 11.5, weight: .semibold)).foregroundStyle(.primary)
                    if !trace.detail.isEmpty {
                        Text(trace.detail).font(.system(size: 10.5)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                }
            }
            .padding(.horizontal, 9).padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading)
            .background(MacDesignColor.danger.opacity(0.065), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
            .overlay { RoundedRectangle(cornerRadius: 9, style: .continuous).stroke(MacDesignColor.danger.opacity(0.18), lineWidth: 0.5) }
        } else if trace.kind == .status, trace.state.isTerminal {
            Text(trace.detail).font(.system(size: 11.5)).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled).padding(.vertical, 2)
        } else {
            MacThinkingPhaseRow(trace: trace, summary: conciseProcessSummary(for: trace))
        }
    }

    private func conciseProcessSummary(for trace: MacAssistantTrace) -> String {
        if trace.kind == .status {
            return switch trace.state {
            case .failed: String(localized: "Failed")
            case .cancelled: String(localized: "Cancelled")
            case .incomplete: trace.title
            case .completed: String(localized: "Completed")
            case .waiting: String(localized: "Waiting")
            case .running: trace.title == "Nola" ? String(localized: "Nola is processing") : trace.title
            }
        }
        let summary = MacThinkingActivityFormatter.currentStep(from: trace.detail, maximumLength: 140)
        return summary == String(localized: "Working…") ? String(localized: "Thinking") : summary
    }
}

/// The process disclosure and stage already give a group its heading.
/// One row per call preserves the current reader as calls arrive.
private struct MacGroupedToolTraceRow: View {
    let group: MacAssistantTraceGroup

    var body: some View {
        ForEach(group.traces) { trace in MacTraceRow(trace: trace) }
    }
}

struct MacThinkingPhaseRow: View {
    let trace: MacAssistantTrace
    let summary: String
    @State private var localExpanded = false
    @Environment(\.journalPresentationOwner) private var journalOwner
    @Environment(\.journalProcessPartIDs) private var processPartIDs

    private var isExpanded: Bool {
        get { trace.externalID.flatMap { journalOwner?.expansions[$0]?.userChoice } ?? localExpanded }
        nonmutating set {
            if let journalOwner, let partID = trace.externalID {
                var choice = journalOwner.expansions[partID] ?? MacJournalActivityExpansion()
                choice.setExpanded(newValue); journalOwner.expansions[partID] = choice
            } else { localExpanded = newValue }
        }
    }

    init(trace: MacAssistantTrace, summary: String) { self.trace = trace; self.summary = summary }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                isExpanded.toggle()
                if isExpanded { journalOwner?.retainProcessExpansion(partIDs: trace.externalID.map { [$0] } ?? [], in: processPartIDs) }
            } label: {
                HStack(alignment: .center, spacing: 8) {
                    Circle().fill(trace.state == .running ? Color.accentColor : Color.secondary.opacity(0.55)).frame(width: 5, height: 5).frame(width: 16, height: 16)
                    Text(summary).font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    if !trace.detail.isEmpty {
                        Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(.tertiary)
                            .frame(width: 18, height: 18).rotationEffect(.degrees(isExpanded ? 180 : 0))
                            .animation(ReasoningMotion.reveal, value: isExpanded)
                    }
                }
            }
            .buttonStyle(MacPressFeedbackButtonStyle()).disabled(trace.detail.isEmpty)
            .help(isExpanded ? String(localized: "Collapse Details") : String(localized: "Expand Details"))

            ReasoningReveal(expanded: isExpanded && !trace.detail.isEmpty) {
                Text(trace.detail).font(.system(size: 11)).foregroundStyle(.secondary).lineSpacing(2)
                    .textSelection(.enabled).fixedSize(horizontal: false, vertical: true).padding(.leading, 24).padding(.top, 4)
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Compact single-line live tool status row shown inside the pre-answer process
/// drawer so parallel and sequential tool executions stay visible without yo-yoing.
struct MacCompactLiveToolRow: View {
    let title: String
    let target: String?
    let state: String

    private var isRunning: Bool {
        state == "running" || state == "pending" || state == "waiting"
    }

    var body: some View {
        HStack(spacing: 6) {
            Group {
                if isRunning {
                    MacBreathingStatusLight(diameter: 12, dotScale: 1.2)
                } else if state == "failed" || state == "incomplete" {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(MacDesignColor.danger)
                } else if state == "cancelled" {
                    Image(systemName: "stop.circle")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(.secondary)
                } else {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(MacDesignColor.success.opacity(0.85))
                }
            }
            .frame(width: 14, height: 14)
            .accessibilityHidden(true)

            Text(verbatim: title)
                .font(.system(size: 12, weight: isRunning ? .medium : .regular))
                .foregroundStyle(isRunning ? .primary : .secondary)
                .lineLimit(1)
                .truncationMode(.tail)

            if let target, !target.isEmpty {
                Text(verbatim: target)
                    .font(.system(size: 11.5, design: .monospaced))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            Spacer(minLength: 0)
        }
        .frame(minHeight: 19, alignment: .leading)
        .transition(.opacity)
    }
}

/// Display-synced adaptive streaming renderer for live reasoning previews inside
/// the process drawer so thinking text glides at 60/120Hz just like main prose.
struct MacLiveStreamingReasoningText: View {
    let text: String
    let isStreaming: Bool
    @StateObject private var presentation: AppleMarkdownPresentationScheduler

    init(text: String, isStreaming: Bool) {
        self.text = text
        self.isStreaming = isStreaming
        _presentation = StateObject(wrappedValue: AppleMarkdownPresentationScheduler(
            .init(content: text, isStreaming: isStreaming)
        ))
    }

    private func attributedText(_ source: String, reveals: [AppleInlineAppendRevealState.Segment]) -> Text {
        guard !reveals.isEmpty else { return Text(verbatim: source) }
        var output = Text(verbatim: "")
        var cursor = 0
        let count = source.count
        var index = source.startIndex
        for reveal in reveals {
            let lower = max(cursor, min(count, reveal.range.lowerBound))
            let upper = max(lower, min(count, reveal.range.upperBound))
            if cursor < lower {
                let next = source.index(index, offsetBy: lower - cursor)
                output = output + Text(verbatim: String(source[index..<next]))
                index = next
                cursor = lower
            }
            if lower < upper {
                let next = source.index(index, offsetBy: upper - lower)
                output = output + Text(verbatim: String(source[index..<next]))
                    .customAttribute(ApplePhraseRevealAttribute(id: reveal.id))
                index = next
                cursor = upper
            }
        }
        if cursor < count {
            output = output + Text(verbatim: String(source[index...]))
        }
        return output
    }

    var body: some View {
        let displayed = presentation.snapshot.content
        Group {
            if isStreaming || presentation.hasStreamed {
                AppleStreamingInlineText(
                    renderedText: displayed,
                    streaming: presentation.snapshot.isStreaming,
                    visiblePrefixCount: 0
                ) { reveals in
                    attributedText(displayed, reveals: reveals)
                }
            } else {
                Text(verbatim: displayed)
            }
        }
        .font(.callout)
        .foregroundStyle(.secondary)
        .lineSpacing(2)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background {
            if presentation.needsFrameTick {
                TimelineView(.animation) { timeline in
                    Color.clear
                        .onChange(of: timeline.date) { _, now in
                            presentation.tick(at: now)
                        }
                }
                .frame(width: 0, height: 0)
            }
        }
        .onChange(of: AppleMarkdownRenderSnapshot(content: text, isStreaming: isStreaming), initial: true) { _, next in
            presentation.submit(next)
        }
        .onDisappear { presentation.cancel() }
        .transaction { $0.animation = nil }
    }
}

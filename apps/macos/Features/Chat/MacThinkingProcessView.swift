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
                              summary: .init(traces: traces, answerFollows: answerFollows), delivery: delivery) { previewOnly in
            if previewOnly {
                if let latest = traces.last(where: { $0.kind == .thinking }) {
                    Text(verbatim: latest.detail).font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                }
            } else { history }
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

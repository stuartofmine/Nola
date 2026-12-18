// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Presents the ordered reasoning and tool activity for one macOS assistant turn.

import SwiftUI

enum MacThinkingDisclosurePolicy {
    static func showsTimeline(
        isStreaming: Bool,
        hasFailedTrace: Bool,
        hasExplicitDisclosureChoice: Bool,
        isExpanded: Bool
    ) -> Bool {
        // Permission, input and blocking-error surfaces remain outside this
        // disclosure. Streaming and failed internal steps do not open details.
        return hasExplicitDisclosureChoice && isExpanded
    }
}

struct MacThinkingProcessRow: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let traces: [MacAssistantTrace]
    let isStreaming: Bool
    var hasStartedText: Bool = false
    @State private var isExpanded: Bool
    @State private var hasExplicitDisclosureChoice: Bool
    @State private var historyEndID: UUID?
    @State private var thinkingStartedAt: Date?
    @State private var thinkingDurationSeconds: Int?
    @State private var shimmerPhase: CGFloat = -1.0

    init(
        traces: [MacAssistantTrace],
        isStreaming: Bool,
        hasStartedText: Bool = false,
        initiallyExpanded: Bool = false
    ) {
        self.traces = traces
        self.isStreaming = isStreaming
        self.hasStartedText = hasStartedText
        _isExpanded = State(initialValue: initiallyExpanded)
        _hasExplicitDisclosureChoice = State(initialValue: initiallyExpanded)
    }

    private struct StageTimelineSection: Identifiable {
        let id: String
        let stage: MacExecutionStage?
        let groups: [MacAssistantTraceGroup]

        var toolCount: Int {
            groups.reduce(0) { $0 + ($1.isToolGroup ? $1.traces.count : 0) }
        }
    }

    private var visibleTraces: [MacAssistantTrace] {
        MacAssistantArtifactPresentationPolicy.visibleProcessTraces(traces)
    }

    private var toolTraceCount: Int {
        visibleTraces.reduce(0) { $0 + ($1.kind == .tool ? 1 : 0) }
    }

    private var activeTargetChip: String? {
        guard isStreaming,
              let runningTool = visibleTraces.last(where: { $0.kind == .tool && ($0.state == .running || $0.state == .waiting) }) else {
            return nil
        }
        if let fileTarget = MacExecutionStage.conciseTarget(from: runningTool.affectedFiles?.first) {
            return fileTarget
        }
        let detail = runningTool.detail.trimmingCharacters(in: .whitespacesAndNewlines)
        if !detail.isEmpty && detail != runningTool.title {
            return detail.count > 44 ? String(detail.prefix(43)) + "…" : detail
        }
        return nil
    }

    private var displayedTraceGroups: [MacAssistantTraceGroup] {
        MacAssistantTraceTimelinePolicy.groupedDetailTraces(tracePage.traces)
    }

    private var stagedTimelineSections: [StageTimelineSection] {
        var sections: [StageTimelineSection] = []
        var currentStage: MacExecutionStage?
        var currentGroups: [MacAssistantTraceGroup] = []

        func flush() {
            guard !currentGroups.isEmpty else { return }
            let id = "\(currentStage?.rawValue ?? "non-tool")-\(currentGroups[0].id)"
            sections.append(StageTimelineSection(id: id, stage: currentStage, groups: currentGroups))
            currentStage = nil
            currentGroups.removeAll(keepingCapacity: true)
        }

        for group in displayedTraceGroups {
            if group.isToolGroup {
                let stage = MacExecutionStage.from(capabilityID: group.representative.capabilityID)
                if currentStage == stage {
                    currentGroups.append(group)
                } else {
                    flush()
                    currentStage = stage
                    currentGroups = [group]
                }
            } else {
                flush()
                sections.append(
                    StageTimelineSection(
                        id: "step-\(group.id)",
                        stage: nil,
                        groups: [group]
                    )
                )
            }
        }
        flush()
        return sections
    }

    private var tracePage: MacAssistantTraceTimelinePolicy.Page {
        MacAssistantTraceTimelinePolicy.page(visibleTraces, endingAt: historyEndID)
    }

    private var hasFailedTrace: Bool {
        visibleTraces.contains(where: { $0.state == .failed })
    }

    private var title: String {
        MacAssistantProcessTitlePolicy.title(
            traces: visibleTraces,
            isStreaming: isStreaming
        )
    }

    private var showsTimeline: Bool {
        MacThinkingDisclosurePolicy.showsTimeline(
            isStreaming: isStreaming,
            hasFailedTrace: hasFailedTrace,
            hasExplicitDisclosureChoice: hasExplicitDisclosureChoice,
            isExpanded: isExpanded
        )
    }

    private var collapsedTitle: String {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            return trimmed
        }
        return isStreaming
            ? String(localized: "Processing…", table: "Chat")
            : String(localized: "Thinking Process")
    }

    private var activeThinkingTrace: MacAssistantTrace? {
        guard isStreaming, !hasStartedText else { return nil }
        let hasRunningTool = visibleTraces.contains { $0.kind == .tool && ($0.state == .running || $0.state == .waiting) }
        guard !hasRunningTool else { return nil }
        return visibleTraces.last {
            $0.kind == .thinking && !$0.detail.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
    }

    private var isActivelyThinking: Bool {
        activeThinkingTrace != nil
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
        guard let detail = activeThinkingTrace?.detail else { return nil }
        let lines = detail.components(separatedBy: .newlines)
        for rawLine in lines.reversed() {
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

    private var hasRunningTool: Bool {
        visibleTraces.contains { $0.kind == .tool && ($0.state == .running || $0.state == .waiting) }
    }

    private var isLiveProcessActive: Bool {
        isStreaming && (isActivelyThinking || hasRunningTool || !hasStartedText)
    }

    private func headerDisplayTitle(at now: Date) -> String {
        if isActivelyThinking {
            let start = thinkingStartedAt ?? now
            let elapsed = max(0, Int(now.timeIntervalSince(start)))
            if elapsed >= 1 {
                return String(format: String(localized: "mac.thinking.live_seconds"), elapsed)
            }
            return collapsedTitle
        }
        if isLiveProcessActive {
            let runningTool = visibleTraces.last(where: { $0.kind == .tool && ($0.state == .running || $0.state == .waiting) })
            let base: String
            if let runningTool {
                let realTitle = runningTool.title.trimmingCharacters(in: .whitespacesAndNewlines)
                if !realTitle.isEmpty,
                   realTitle.caseInsensitiveCompare(runningTool.capabilityID ?? "") != .orderedSame {
                    base = realTitle
                } else {
                    base = collapsedTitle
                }
            } else {
                base = String(localized: "Thinking")
            }
            let start = thinkingStartedAt ?? now
            let elapsed = max(0, Int(now.timeIntervalSince(start)))
            return elapsed >= 1 ? "\(base) · \(elapsed)s" : base
        }
        if let secs = thinkingDurationSeconds, secs >= 1, toolTraceCount == 0 {
            return String(format: String(localized: "mac.thinking.thought_for_seconds"), secs)
        }
        return showsTimeline ? title : collapsedTitle
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                let nextValue = !showsTimeline
                hasExplicitDisclosureChoice = true
                isExpanded = nextValue
            } label: {
            HStack(alignment: .center, spacing: 8) {
                Group {
                    if isLiveProcessActive {
                        MacBreathingStatusLight(diameter: 16)
                    } else {
                        Image(systemName: "list.bullet")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(.secondary)
                    }
                }
                .frame(width: 16, height: 16)

                if isLiveProcessActive {
                    TimelineView(.periodic(from: .now, by: 1.0)) { context in
                        let labelText = headerDisplayTitle(at: context.date)
                        HStack(spacing: 6) {
                            Text(labelText)
                                .font(.system(size: 11.5, weight: .semibold).monospacedDigit())
                                .foregroundStyle(.secondary)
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
                                        .mask(Text(labelText).font(.system(size: 11.5, weight: .semibold).monospacedDigit()))
                                    }
                                }
                                .lineLimit(1)

                            if isActivelyThinking, let heading = activeThinkingHeading {
                                Text(verbatim: "· \(heading)")
                                    .font(.system(size: 11.5, weight: .regular))
                                    .foregroundStyle(.tertiary)
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                            }
                        }
                    }
                } else {
                    Text(headerDisplayTitle(at: .now))
                        .font(.system(size: 11.5, weight: .semibold).monospacedDigit())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }

                if let targetChip = activeTargetChip {
                    Text(verbatim: targetChip)
                        .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1.5)
                        .background(Color.primary.opacity(0.05), in: Capsule())
                }

                Spacer(minLength: 8)
                if toolTraceCount > 0 {
                    HStack(spacing: 3) {
                        Image(systemName: "wrench.and.screwdriver")
                            .font(.system(size: 10, weight: .medium))
                        Text(verbatim: String(toolTraceCount))
                            .font(.system(size: 11, weight: .medium).monospacedDigit())
                    }
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1.5)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                    .accessibilityLabel(Text("Tool calls", tableName: "Chat"))
                    .accessibilityValue(Text(verbatim: String(toolTraceCount)))
                }
                    Image(systemName: "chevron.down")
                        .font(.system(size: 8.5, weight: .semibold))
                        .foregroundStyle(.tertiary)
                        .frame(width: 18, height: 18)
                        .rotationEffect(.degrees(showsTimeline ? 180 : 0))
                        .animation(reduceMotion ? nil : ReasoningMotion.reveal, value: showsTimeline)
            }
            .contentShape(Rectangle())
            }
            .buttonStyle(MacActionButtonStyle())
            .help(showsTimeline ? String(localized: "Collapse Details") : String(localized: "Expand Details"))
            .accessibilityLabel(title)
            .accessibilityValue(
                showsTimeline
                    ? String(localized: "Expanded")
                    : String(localized: "Collapsed")
            )

            ReasoningReveal(expanded: activeThinkingTrace != nil && !showsTimeline) {
                if let activeThinking = activeThinkingTrace {
                    let previewText = Self.cleanLivePreview(activeThinking.detail)
                    let needsTopMask = previewText.count > 120 || previewText.components(separatedBy: .newlines).count > 3
                    ScrollViewReader { proxy in
                        ScrollView(.vertical, showsIndicators: false) {
                            VStack(alignment: .leading, spacing: 0) {
                                Text(verbatim: previewText)
                                    .font(.system(size: 12))
                                    .foregroundStyle(.secondary.opacity(0.88))
                                    .lineSpacing(3)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .transaction { $0.animation = nil }
                                Color.clear
                                    .frame(height: 1)
                                    .id("mac-thinking-live-bottom")
                            }
                            .padding(.top, 4)
                            .padding(.bottom, 2)
                        }
                        .frame(maxHeight: 78)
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
                                .fill(MacDesignColor.hairline)
                                .frame(width: 2)
                                .padding(.leading, 7)
                        }
                        .padding(.top, 4)
                        .padding(.bottom, 6)
                        .onChange(of: activeThinking.detail) { _, _ in
                            proxy.scrollTo("mac-thinking-live-bottom", anchor: .bottom)
                        }
                        .onAppear {
                            proxy.scrollTo("mac-thinking-live-bottom", anchor: .bottom)
                        }
                    }
                }
            }

            ReasoningReveal(expanded: showsTimeline) {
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
                        }
                        .buttonStyle(MacActionButtonStyle())
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                    }
                    ForEach(stagedTimelineSections) { section in
                        if let stage = section.stage, section.toolCount >= 2 {
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 6) {
                                    Image(systemName: stage.symbolName)
                                        .font(.system(size: 10, weight: .semibold))
                                        .foregroundStyle(.tertiary)
                                    Text(verbatim: "\(stage.groupTitle) · \(section.toolCount)")
                                        .font(.system(size: 10.5, weight: .semibold))
                                        .foregroundStyle(.tertiary)
                                }
                                .padding(.top, 2)

                                ForEach(section.groups) { group in
                                    MacGroupedToolTraceRow(group: group)
                                }
                            }
                        } else {
                            ForEach(section.groups) { group in
                                if group.isToolGroup {
                                    MacGroupedToolTraceRow(group: group)
                                } else {
                                    thinkingStepView(trace: group.representative)
                                }
                            }
                        }
                    }
                }
                .padding(.leading, 18)
                .padding(.top, 7)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .animation(nil, value: visibleTraces)
        .onAppear {
            if isStreaming && thinkingStartedAt == nil {
                thinkingStartedAt = Date()
            }
            if isActivelyThinking && !reduceMotion {
                shimmerPhase = -0.8
                withAnimation(.linear(duration: 2.0).repeatForever(autoreverses: false)) {
                    shimmerPhase = 1.6
                }
            }
        }
        .onChange(of: hasStartedText) { _, started in
            if started && isExpanded {
                isExpanded = false
            }
        }
        .onChange(of: isStreaming) { wasStreaming, nowStreaming in
            if nowStreaming {
                if thinkingStartedAt == nil { thinkingStartedAt = Date() }
            } else if wasStreaming, let started = thinkingStartedAt {
                thinkingDurationSeconds = max(1, Int(round(Date().timeIntervalSince(started))))
                thinkingStartedAt = nil
                shimmerPhase = -0.8
            }
        }
        .onChange(of: isActivelyThinking) { _, isActive in
            if isActive {
                if thinkingStartedAt == nil { thinkingStartedAt = Date() }
                if !reduceMotion {
                    shimmerPhase = -0.8
                    withAnimation(.linear(duration: 2.0).repeatForever(autoreverses: false)) {
                        shimmerPhase = 1.6
                    }
                }
            } else {
                shimmerPhase = -0.8
            }
        }
    }

    @ViewBuilder
    private func thinkingStepView(trace: MacAssistantTrace) -> some View {
        if trace.kind == .status, trace.state == .failed {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(MacDesignColor.danger)
                    .padding(.top, 1)
                VStack(alignment: .leading, spacing: 3) {
                    Text(trace.title)
                        .font(.system(size: 11.5, weight: .semibold))
                        .foregroundStyle(.primary)
                    if !trace.detail.isEmpty {
                        Text(trace.detail)
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                }
            }
            .padding(.horizontal, 9)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(MacDesignColor.danger.opacity(0.065), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .stroke(MacDesignColor.danger.opacity(0.18), lineWidth: 0.5)
            }
        } else if trace.kind == .status, trace.state.isTerminal {
            Text(trace.detail)
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
                .padding(.vertical, 2)
        } else {
            MacThinkingPhaseRow(
                trace: trace,
                summary: conciseThinkingSummary(for: trace)
            )
        }
    }

    private func conciseThinkingSummary(for trace: MacAssistantTrace) -> String {
        conciseProcessSummary(for: trace)
    }

    private func conciseProcessSummary(for trace: MacAssistantTrace) -> String {
        if trace.kind == .status {
            switch trace.state {
            case .failed:
                return String(localized: "Failed")
            case .cancelled:
                return String(localized: "Cancelled")
            case .incomplete:
                return trace.title
            case .completed:
                return String(localized: "Completed")
            case .waiting:
                return String(localized: "Waiting")
            case .running:
                return trace.title == "Nola"
                    ? String(localized: "Nola is processing")
                    : trace.title
            }
        }
        let summary = MacThinkingActivityFormatter.currentStep(
            from: trace.detail,
            maximumLength: 140
        )
        return summary == String(localized: "Working…")
            ? String(localized: "Thinking")
            : summary
    }
}

private struct MacGroupedToolTraceRow: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let group: MacAssistantTraceGroup
    @State private var isExpanded = false

    private var trace: MacAssistantTrace { group.representative }

    private var operationTitle: String {
        MacToolPresentationPolicy.displayTitle(for: trace)
    }

    private var title: String {
        let operation = group.state == .running || group.state == .waiting
            ? "\(String(localized: "Running")) \(operationTitle)"
            : operationTitle
        return group.traces.count > 1 ? "\(operation) · \(group.traces.count)" : operation
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button {
                isExpanded.toggle()
            } label: {
                HStack(spacing: 8) {
                    if group.state == .running {
                        MacBreathingStatusLight(diameter: 16)
                    } else {
                        Image(systemName: trace.toolSymbol)
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(group.state == .failed ? MacDesignColor.danger : Color.secondary)
                            .frame(width: 16, height: 16)
                    }
                    Text(title)
                        .font(.system(size: 11.5, weight: .semibold))
                        .foregroundStyle(group.state == .failed ? MacDesignColor.danger : Color.secondary)
                        .lineLimit(1)
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.down")
                        .font(.system(size: 8.5, weight: .semibold))
                        .foregroundStyle(.tertiary)
                        .frame(width: 18, height: 18)
                        .rotationEffect(.degrees(isExpanded ? 180 : 0))
                        .animation(reduceMotion ? nil : ReasoningMotion.reveal, value: isExpanded)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(MacPressFeedbackButtonStyle())
            .help(isExpanded ? String(localized: "Collapse Details") : String(localized: "Expand Details"))

            ReasoningReveal(expanded: isExpanded) {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(group.traces) { trace in
                        MacTraceRow(
                            trace: trace,
                            initiallyExpanded: false,
                            allowsCollapse: true
                        )
                    }
                }
                .padding(.leading, 18)
                .padding(.top, 7)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }
}

struct MacThinkingPhaseRow: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let trace: MacAssistantTrace
    let summary: String
    @State private var localExpanded: Bool
    @Environment(\.journalPresentationOwner) private var journalOwner
    @Environment(\.journalProcessPartIDs) private var processPartIDs

    private var isExpanded: Bool {
        get { trace.externalID.flatMap { journalOwner?.expansions[$0]?.userChoice } ?? localExpanded }
        nonmutating set {
            if let journalOwner, let partID = trace.externalID {
                var choice = journalOwner.expansions[partID] ?? MacJournalActivityExpansion()
                choice.setExpanded(newValue)
                journalOwner.expansions[partID] = choice
            } else { localExpanded = newValue }
        }
    }

    init(trace: MacAssistantTrace, summary: String) {
        self.trace = trace
        self.summary = summary
        _localExpanded = State(initialValue: false)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                isExpanded.toggle()
                if isExpanded { journalOwner?.retainProcessExpansion(partIDs: trace.externalID.map { [$0] } ?? [], in: processPartIDs) }
            } label: {
                HStack(alignment: .center, spacing: 8) {
                    Circle()
                        .fill(trace.state == .running ? Color.accentColor : Color.secondary.opacity(0.55))
                        .frame(width: 5, height: 5)
                        .frame(width: 16, height: 16)
                    Text(summary)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    if !trace.detail.isEmpty {
                        Image(systemName: "chevron.down")
                            .font(.system(size: 8, weight: .semibold))
                            .foregroundStyle(.tertiary)
                            .frame(width: 18, height: 18)
                            .rotationEffect(.degrees(isExpanded ? 180 : 0))
                            .animation(reduceMotion ? nil : ReasoningMotion.reveal, value: isExpanded)
                    }
                }
            }
            .buttonStyle(MacPressFeedbackButtonStyle())
            .disabled(trace.detail.isEmpty)
            .help(isExpanded ? String(localized: "Collapse Details") : String(localized: "Expand Details"))

            ReasoningReveal(expanded: isExpanded && !trace.detail.isEmpty) {
                Text(trace.detail)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .lineSpacing(2)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 24)
                    .padding(.top, 4)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

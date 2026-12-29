// SPDX-License-Identifier: AGPL-3.0-only
//! Presentation-only activity groups. The canonical sequence is never rewritten.
import SwiftUI

nonisolated enum AppleMessagePartFlowKind { case reasoning, tool, progress, content }
nonisolated enum AppleMessagePartSegmentKind { case process, content }

nonisolated struct AppleMessagePartFlowSegment<Part>: Identifiable {
    let id: String
    let kind: AppleMessagePartSegmentKind
    var parts: [Part]
}

nonisolated enum AppleMessagePartFlow {
    /// A single call already has a live heading. Only preview a drawer when
    /// there's additional content, and keep a user's decision across updates.
    static func detailsOpen(
        activity: CorePresentationPolicy.ReplyActivity, choice: Bool?,
        beforeAnswer: Bool, hasReasoning: Bool, multipleTools: Bool
    ) -> Bool {
        if let choice { return choice }
        if beforeAnswer && (hasReasoning || multipleTools) { return true }
        return CorePresentationPolicy.replyDetailsOpen(activity: activity, hasReasoning: hasReasoning, choice: nil)
    }

    /// Resolve message-owned Part choices after a segment regroup. An explicit
    /// collapse wins; native transient state never becomes a Core Run fact.
    static func expansionChoice<Choices: Sequence>(_ choices: Choices) -> Bool? where Choices.Element == Bool {
        var expanded: Bool?
        for choice in choices {
            if !choice { return false }
            expanded = true
        }
        return expanded
    }

    /// Inspect the canonical order before grouping the activity parts. A
    /// preamble before a tool is different from a reply after that tool.
    /// Ignore empty text, attachments and sources by returning nil.
    static func answerFollowsActivity<Part>(_ parts: [Part], kind: (Part) -> AppleMessagePartFlowKind?) -> Bool {
        for part in parts.reversed() {
            if let kind = kind(part) { return kind == .content }
        }
        return false
    }

    /// Only text before a tool with a subsequent visible answer is progress.
    /// If the last tool has no answer, leave every text part visible.
    static func progressIDs<Part>(in parts: [Part], id: (Part) -> String,
                                  kind: (Part) -> AppleMessagePartFlowKind?) -> Set<String> {
        var ids = Set<String>()
        var hasAnswer = false
        var beforeTool = false
        for part in parts.reversed() {
            switch kind(part) {
            case .tool:
                guard hasAnswer else { return [] }
                beforeTool = true
            case .content:
                if beforeTool { ids.insert(id(part)) } else { hasAnswer = true }
            default: continue
            }
        }
        return ids
    }

    /// A single activity row stays where the first activity appeared, even if
    /// later tools follow prose. Text, approvals and artifacts keep their order.
    static func segments<Part>(_ parts: [Part], id: (Part) -> String,
                               singleActivityRow: Bool = false,
                               kind: (Part) -> AppleMessagePartFlowKind) -> [AppleMessagePartFlowSegment<Part>] {
        var result: [AppleMessagePartFlowSegment<Part>] = []
        var activityIndex: Int?
        for part in parts {
            let tag = kind(part)
            let process = tag != .content
            if process, let activityIndex {
                result[activityIndex].parts.append(part)
                continue
            }
            if process { activityIndex = result.count }
            else if !singleActivityRow { activityIndex = nil }
            // Folding an earlier progress note must not replace the disclosure
            // or its scroll state when the final answer arrives.
            let anchor = tag == .progress ? parts.first {
                let tag = kind($0)
                return tag == .tool || tag == .reasoning
            } ?? part : part
            result.append(.init(id: (process ? "process:" : "part:") + id(anchor),
                                kind: process ? .process : .content, parts: [part]))
        }
        return result
    }
}

/// Keep the text at its reading width and reveal it from the top. The timeline
/// receives an intermediate height on every frame, including on reversal.
private struct ReasoningRevealLayout: Layout {
    var fraction: CGFloat
    var animatableData: CGFloat {
        get { fraction }
        set { fraction = newValue }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let body = subviews.first else { return .zero }
        let size = body.sizeThatFits(.init(width: proposal.width, height: nil))
        return CGSize(width: size.width, height: size.height * min(1, max(0, fraction)))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, anchor: .topLeading,
                             proposal: .init(width: bounds.width, height: nil))
    }
}

enum ReasoningMotion {
    static let handoff = Animation.timingCurve(0.2, 0.75, 0.26, 1, duration: NolaReplyMotion.handoff)
    static let answer = AnyTransition.asymmetric(
        insertion: .opacity,
        removal: .identity
    )
    static let reveal = Animation.timingCurve(0.32, 0.72, 0, 1, duration: 0.28)
    static let surface = Animation.timingCurve(0.32, 0.72, 0, 1, duration: 0.24)
}

struct ReasoningReveal<Content: View>: View {
    let expanded: Bool
    let content: () -> Content
    @State private var retained: Bool
    @State private var fraction: CGFloat

    init(expanded: Bool, @ViewBuilder content: @escaping () -> Content) {
        self.expanded = expanded
        self.content = content
        _retained = State(initialValue: expanded)
        _fraction = State(initialValue: expanded ? 1 : 0)
    }

    var body: some View {
        ReasoningRevealLayout(fraction: fraction) {
            if expanded || retained {
                VStack(alignment: .leading, spacing: 0) { content() }
                    // Only the clipping boundary and opacity animate.
                    // Descendant labels and nested scroll positions must not crossfade or jump.
                    .transaction { $0.animation = nil }
                    .transition(.identity)
            }
        }
        .clipped()
        .opacity(Double(min(1, max(0, fraction * 1.18))))
        .allowsHitTesting(expanded)
        .accessibilityHidden(!expanded)
        .onChange(of: expanded) { _, open in
            if open { retained = true }
            withAnimation(ReasoningMotion.reveal, completionCriteria: .removed) {
                fraction = open ? 1 : 0
            } completion: {
                // A second tap may already have reversed the collapse.
                if !open && fraction == 0 { retained = false }
            }
        }
    }
}

/// Only the highlight moves. Title changes stay on the same baseline and do
/// not make the transcript or the disclosure button run a display timer.
struct AppleReplyActivityTitle: View {
    private let title: String
    private let active: Bool
    private let color: Color?
    private let phase: String

    init(_ title: String, active: Bool, color: Color? = nil, phase: String? = nil) {
        self.title = title
        self.active = active
        self.color = color
        self.phase = phase ?? title
    }

    var body: some View {
        AppleReplyActivityText(text: Text(verbatim: title), active: active, color: color)
            .lineLimit(1)
            .truncationMode(.middle)
            // Animate one label. A cross-fade would temporarily superimpose
            // the outgoing receipt and the incoming reasoning text.
            .keyframeAnimator(initialValue: 1.0, trigger: phase) { content, opacity in
                content.opacity(opacity)
            } keyframes: { _ in
                MoveKeyframe(NolaReplyMotion.appendOpacity)
                CubicKeyframe(1.0, duration: NolaReplyMotion.handoff)
            }
    }
}

struct AppleReplyActivityText: View {
    let text: Text
    let active: Bool
    var color: Color?
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let ink = color ?? (active ? .primary : .secondary)
        text
            .foregroundStyle(active && contrast != .increased ? ink.opacity(NolaReplyMotion.activeOpacity) : ink)
            .contentTransition(.identity)
            .overlay {
                if active && scenePhase == .active {
                    AppleReplyHighlight()
                        .mask(text.foregroundStyle(.white).contentTransition(.identity))
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                        .transition(.identity)
                }
            }
            .animation(ReasoningMotion.handoff, value: active)
    }
}

private struct AppleReplyHighlight: View {
    var body: some View {
        // Unit coordinates keep the highlight proportional to the actual text
        // after font resizing, localization and middle truncation.
        TimelineView(.animation(minimumInterval: 1.0 / 30)) { frame in
            let period = NolaReplyMotion.sweep
            let phase = frame.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: period) / period
            let band = NolaReplyMotion.bandFraction
            let start = phase * (1 + band) - band
            LinearGradient(colors: [.clear, .primary, .clear],
                           startPoint: UnitPoint(x: start, y: 0.5),
                           endPoint: UnitPoint(x: start + band, y: 0.5))
        }
    }
}

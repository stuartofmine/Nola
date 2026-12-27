// SPDX-License-Identifier: Apache-2.0
//! Presentation-only activity groups. The canonical sequence is never rewritten.
import SwiftUI

nonisolated enum AppleMessagePartFlowKind { case reasoning, tool, content }
nonisolated enum AppleMessagePartSegmentKind { case process, content }

nonisolated struct AppleMessagePartFlowSegment<Part>: Identifiable {
    let id: String
    let kind: AppleMessagePartSegmentKind
    var parts: [Part]
}

nonisolated enum AppleMessagePartFlow {
    /// Resolve message-owned Part choices after a segment regroup. An explicit
    /// collapse wins; native transient state never becomes a Core Run fact.
    static func isExpanded<Choices: Sequence>(choices: Choices, defaultExpanded: Bool) -> Bool where Choices.Element == Bool {
        var expanded = defaultExpanded
        for choice in choices {
            if !choice { return false }
            expanded = true
        }
        return expanded
    }

    /// A single activity row stays where the first activity appeared, even if
    /// later tools follow prose. Text, approvals and artifacts keep their order.
    static func segments<Part>(_ parts: [Part], id: (Part) -> String,
                               singleActivityRow: Bool = false,
                               kind: (Part) -> AppleMessagePartFlowKind) -> [AppleMessagePartFlowSegment<Part>] {
        var result: [AppleMessagePartFlowSegment<Part>] = []
        var activityIndex: Int?
        for part in parts {
            let process = kind(part) != .content
            if process, let activityIndex {
                result[activityIndex].parts.append(part)
                continue
            }
            if process { activityIndex = result.count }
            else if !singleActivityRow { activityIndex = nil }
            result.append(.init(id: (process ? "process:" : "part:") + id(part),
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
                    // Animate the clipping boundary and gentle glide/fade only.
                    // Descendant labels and nested scroll positions must not crossfade or jump.
                    .transaction { $0.animation = nil }
                    .transition(.identity)
            }
        }
        .clipped()
        .opacity(Double(min(1, max(0, fraction * 1.18))))
        .offset(y: (1 - fraction) * -4)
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

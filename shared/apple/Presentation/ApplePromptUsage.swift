// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// A request uses the input budget reported by Core. The model window also
/// includes reserved output and is displayed separately.
nonisolated struct ApplePromptUsage: Equatable, Sendable {
    let used: Int
    let limit: Int

    var fraction: Double {
        guard limit > 0 else { return 0 }
        return min(1, Double(max(0, used)) / Double(limit))
    }

    var percentText: String {
        if fraction > 0, fraction < 0.01 { return "<" + 0.01.formatted(.percent) }
        return fraction.formatted(.percent.precision(.fractionLength(0)))
    }

    var ratio: String { "\(Self.tokens(used)) / \(Self.tokens(limit))" }

    /// The size of a context window, as `nola_types::context_size` writes it: 200000 is 200K, 131072 is 128K, 1048576 is 1M.
    static func contextSize(_ value: Int) -> String {
        let base = value % 1_000 != 0 && value % 1_024 == 0 ? 1_024 : 1_000
        if value < base { return String(max(0, value)) }
        if value < base * base { return "\((value + base / 2) / base)K" }
        let tenths = (value * 10 + base * base / 2) / (base * base)
        return tenths % 10 == 0 ? "\(tenths / 10)M" : "\(tenths / 10).\(tenths % 10)M"
    }

    static func tokens(_ value: Int) -> String {
        let safe = max(0, value)
        if safe >= 1_000_000 { return String(format: "%.1fM", locale: .current, Double(safe) / 1_000_000) }
        if safe >= 1_000 { return String(format: "%.1fK", locale: .current, Double(safe) / 1_000) }
        return String(safe)
    }
}

/// Both labels and arcs use the same Core receipt. If a host supplied only
/// totals, keep the progress bar without guessing how the budget was spent.
struct ApplePromptUsageChart: View {
    let usage: ApplePromptUsage
    let breakdown: AppleConversationProjectionV1.ContextBreakdown?

    private struct Segment: Identifiable {
        let id: String
        let color: Color
        let tokens: Int
        let start, end: Double

        var title: String {
            #if os(macOS)
            NSLocalizedString("inspector.context.category." + id, comment: "Context ring legend segment")
            #else
            NSLocalizedString("chat.context.ring.segment." + id, comment: "Context ring legend segment")
            #endif
        }
    }

    private var segments: [Segment] {
        guard let counts = breakdown else { return [] }
        let parts: [(String, Color, UInt64)] = [
            ("system", .indigo, counts.systemTokens), ("tools", .orange, counts.toolsTokens),
            ("memory", .teal, counts.memoryTokens), ("history", .cyan, counts.historyTokens)
        ]
        let denominator = Double(max(usage.limit, usage.used, 1))
        var cursor = 0, result = [Segment]()
        for (id, color, count) in parts {
            guard let tokens = Int(exactly: count), tokens <= usage.used - cursor else { return [] }
            let start = Double(cursor) / denominator
            cursor += tokens
            result.append(Segment(id: id, color: color, tokens: tokens, start: start, end: Double(cursor) / denominator))
        }
        return cursor == usage.used ? result : []
    }

    var body: some View {
        let parts = segments
        if parts.isEmpty {
            ProgressView(value: usage.fraction).progressViewStyle(.linear)
        } else {
            let legend = VStack(spacing: 7) {
                ForEach(parts) { segment in
                    let tokens = ApplePromptUsage.tokens(segment.tokens)
                    HStack(spacing: 7) {
                        Circle().fill(segment.color).frame(width: 7, height: 7)
                        Text(segment.title).foregroundStyle(.secondary)
                        Spacer(minLength: 4)
                        Text(verbatim: tokens)
                            .fontWeight(.medium).monospacedDigit()
                    }
                    .font(.subheadline)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Text(verbatim: segment.title))
                    .accessibilityValue(Text(verbatim: tokens))
                    .accessibilityIdentifier("chat.context.tokens." + segment.id)
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 20) {
                    ZStack {
                        Circle().strokeBorder(Color.secondary.opacity(0.14), lineWidth: 9)
                        ForEach(parts) { segment in
                            if segment.end > segment.start {
                                Circle().inset(by: 4.5)
                                    .trim(from: segment.start, to: segment.end)
                                    .stroke(segment.color, lineWidth: 9)
                                    .rotationEffect(.degrees(-90))
                            }
                        }
                        Text(verbatim: usage.percentText)
                            .font(.title3.bold().monospacedDigit())
                            .lineLimit(1).minimumScaleFactor(0.75)
                            .foregroundStyle(usage.fraction >= 0.8 ? Color.orange : Color.primary)
                    }
                    .aspectRatio(1, contentMode: .fit)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("chat.context.ring")
                    legend
                }
                .fixedSize(horizontal: false, vertical: true)
                legend
            }
        }
    }
}

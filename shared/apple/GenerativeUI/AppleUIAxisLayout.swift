// SPDX-License-Identifier: AGPL-3.0-only
// Native layout of Core-resolved children; no protocol or data evaluation.
import SwiftUI

/// What Core settled for a child of a row (`settle_rows`): its part of the line, and the width from which it takes a line of its own.
/// A child without it keeps its own size.
nonisolated struct AppleUIRowRoom: Equatable {
    let share, least: CGFloat
    let hug: Bool
}
nonisolated struct AppleUIRowRoomKey: LayoutValueKey {
    static let defaultValue: AppleUIRowRoom? = nil
}

/// A column, or a row which wraps with the same steps as `flex-wrap` on the Web: fill a line, then share what is left of it.
struct AppleUIAxisLayout: Layout {
    let horizontal: Bool
    let justify: String
    let align: String
    var spacing: CGFloat = 12

    private struct Line { var items: [Int] = []; var widths: [CGFloat] = []; var height: CGFloat = 0 }
    private func gaps(_ count: Int) -> CGFloat { spacing * CGFloat(max(0, count - 1)) }
    private func finite(_ value: CGFloat?) -> CGFloat? { value.flatMap { $0.isFinite ? max(0, $0) : nil } }

    private func lines(_ subviews: Subviews, width: CGFloat) -> [Line] {
        let rooms = subviews.map { $0[AppleUIRowRoomKey.self] }
        let natural = subviews.indices.map { i in
            rooms[i].map { !$0.hug } == true ? width : min(width, subviews[i].sizeThatFits(.unspecified).width)
        }
        let basis = subviews.indices.map { i in rooms[i].map { min($0.least, natural[i]) } ?? natural[i] }
        var lines: [Line] = [], line = Line(), used: CGFloat = 0
        for i in subviews.indices {
            // The width a row has reported may come back rounded a little below what its children need.
            if !line.items.isEmpty, used + spacing + basis[i] > width + 0.5 { lines.append(line); line = Line(); used = 0 }
            used += basis[i] + (line.items.isEmpty ? 0 : spacing)
            line.items.append(i)
        }
        if !line.items.isEmpty { lines.append(line) }
        return lines.map { line in
            var line = line
            line.widths = line.items.map { basis[$0] }
            var open = line.items.indices.filter { rooms[line.items[$0]] != nil }
            while !open.isEmpty {
                let taken = line.items.indices.reduce(0) { $0 + (open.contains($1) ? basis[line.items[$1]] : line.widths[$1]) }
                let free = max(0, width - gaps(line.items.count) - taken)
                let total = open.reduce(0) { $0 + rooms[line.items[$1]]!.share }
                guard total > 0 else { break }
                let grown = open.map { (at: $0, width: basis[line.items[$0]] + free * rooms[line.items[$0]]!.share / total) }
                // One which needs less than its part leaves the rest to the others.
                let full = grown.filter { $0.width > natural[line.items[$0.at]] + 0.01 }
                for child in full.isEmpty ? grown : full { line.widths[child.at] = min(child.width, natural[line.items[child.at]]) }
                if full.isEmpty { break }
                open.removeAll { at in full.contains { $0.at == at } }
            }
            line.height = line.items.indices.map { subviews[line.items[$0]].sizeThatFits(ProposedViewSize(width: line.widths[$0], height: nil)).height }.max() ?? 0
            return line
        }
    }
    private func naturalWidth(_ subviews: Subviews) -> CGFloat {
        subviews.reduce(gaps(subviews.count)) { $0 + $1.sizeThatFits(.unspecified).width }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard horizontal else {
            let offered = finite(proposal.width)
            let sizes = subviews.map { $0.sizeThatFits(ProposedViewSize(width: offered, height: nil)) }
            // A column reports its exact height and never takes what is left of its container.
            return CGSize(width: offered ?? sizes.map(\.width).max() ?? 0, height: sizes.reduce(gaps(sizes.count)) { $0 + $1.height })
        }
        let width = finite(proposal.width) ?? naturalWidth(subviews)
        let lines = lines(subviews, width: width)
        let fills = justify != "start" || subviews.contains { $0[AppleUIRowRoomKey.self].map { !$0.hug } == true }
        let used = lines.map { $0.widths.reduce(gaps($0.widths.count), +) }.max() ?? 0
        return CGSize(width: fills ? width : min(width, used), height: lines.reduce(gaps(lines.count)) { $0 + $1.height })
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard horizontal else {
            let sizes = subviews.map { $0.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil)) }
            let (start, gap) = spread(bounds.height - sizes.reduce(gaps(sizes.count)) { $0 + $1.height }, over: sizes.count)
            var y = bounds.minY + start
            for (view, size) in zip(subviews, sizes) {
                let width = align == "stretch" ? bounds.width : min(size.width, bounds.width)
                view.place(at: CGPoint(x: bounds.minX + aside(bounds.width - width), y: y), anchor: .topLeading, proposal: ProposedViewSize(width: width, height: size.height))
                y += size.height + gap
            }
            return
        }
        var y = bounds.minY
        for line in lines(subviews, width: bounds.width) {
            let (start, gap) = spread(bounds.width - line.widths.reduce(gaps(line.widths.count), +), over: line.items.count)
            var x = bounds.minX + start
            for (i, width) in zip(line.items, line.widths) {
                let height = align == "stretch" ? line.height : subviews[i].sizeThatFits(ProposedViewSize(width: width, height: nil)).height
                subviews[i].place(at: CGPoint(x: x, y: y + aside(line.height - height)), anchor: .topLeading, proposal: ProposedViewSize(width: width, height: height))
                x += width + gap
            }
            y += line.height + spacing
        }
    }

    private func aside(_ spare: CGFloat) -> CGFloat {
        switch align { case "end": max(0, spare); case "center": max(0, spare) / 2; default: 0 }
    }
    /// Where the first child starts, and the gap between two.
    private func spread(_ rest: CGFloat, over count: Int) -> (CGFloat, CGFloat) {
        let rest = max(0, rest), n = CGFloat(max(1, count))
        switch justify {
        case "end": return (rest, spacing)
        case "center": return (rest / 2, spacing)
        case "spaceBetween": return (0, count > 1 ? spacing + rest / (n - 1) : spacing)
        case "spaceAround": return (rest / n / 2, spacing + rest / n)
        case "spaceEvenly": return (rest / (n + 1), spacing + rest / (n + 1))
        default: return (0, spacing)
        }
    }
}

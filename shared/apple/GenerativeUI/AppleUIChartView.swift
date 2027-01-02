// SPDX-License-Identifier: AGPL-3.0-only
// Draws what Core settled for a chart (`a2ui_chart.rs`): names, series, colors, ticks and units.
import SwiftUI

struct AppleUIChartPlot {
    enum Tint { case palette(Int), hex(UInt32) }
    struct Series { let name: String; let tint: Tint; let values: [Double?] }
    var names: [String] = []
    var series: [Series] = []
    var tints: [Tint]?
    var ticks: [Double] = [0, 1]
    var prefix = "", suffix = ""

    init?<JSON: JournalJSONValue>(_ props: [String: JSON]) {
        func number(_ value: JSON?) -> Double? { value?.journalDouble.flatMap { $0.isFinite ? $0 : nil } }
        func tint(_ value: JSON?) -> Tint {
            if let text = value?.journalString, text.hasPrefix("#"), let rgb = UInt32(text.dropFirst(), radix: 16) { return .hex(rgb) }
            return .palette(Int(number(value) ?? 1))
        }
        if let plot = props["plot"]?.journalObject {
            names = plot["names"]?.journalArray?.map { $0.journalString ?? "" } ?? []
            series = plot["series"]?.journalArray?.compactMap(\.journalObject).map { one in
                Series(name: one["name"]?.journalString ?? "", tint: tint(one["color"]), values: one["values"]?.journalArray?.map { number($0) } ?? [])
            } ?? []
            tints = plot["colors"]?.journalArray?.map { tint($0) }
            if let given = plot["ticks"]?.journalArray?.compactMap({ number($0) }), given.count > 1 { ticks = given }
            prefix = plot["prefix"]?.journalString ?? ""; suffix = plot["suffix"]?.journalString ?? ""
        } else {
            // A computer with an earlier version of Nola sends only the points.
            let points = props["series"]?.journalArray?.compactMap { item -> (String, Double)? in
                guard let fields = item.journalObject, let value = number(fields["value"]) else { return nil }
                return (fields["label"]?.journalString ?? "", value)
            } ?? []
            names = points.map { $0.0 }; suffix = props["unit"]?.journalString ?? ""
            if !points.isEmpty { series = [Series(name: "", tint: .palette(1), values: points.map { $0.1 })] }
            if ["pie", "donut"].contains(props["chartType"]?.journalString ?? "") { tints = points.indices.map { .palette($0 % 6 + 1) } }
            let low = points.reduce(0) { min($0, $1.1) }, high = points.reduce(0) { max($0, $1.1) }
            ticks = [low, high > low ? high : low + 1]
        }
        if series.isEmpty { return nil }
    }

    func amount(_ value: Double) -> String {
        (value < 0 ? "-" : "") + prefix + abs(value).formatted(.number.precision(.fractionLength(0...(abs(value) >= 100 ? 1 : 2)))) + suffix
    }
}

private extension AppleUIChartPlot.Tint {
    func color(_ scheme: ColorScheme) -> Color {
        switch self {
        case .palette(let number): let palette = appleUIChartPalette(for: scheme); return palette[(max(1, number) - 1) % palette.count]
        case .hex(let rgb): return Color(red: Double(rgb >> 16 & 0xFF) / 255, green: Double(rgb >> 8 & 0xFF) / 255, blue: Double(rgb & 0xFF) / 255)
        }
    }
}

struct AppleUIChartView: View {
    let plot: AppleUIChartPlot
    let kind: String
    let title, caption: String
    let showLegend: Bool?
    @State private var picked: Int?
    @State private var width: CGFloat = 0
    @Environment(\.colorScheme) private var colorScheme

    private var round: Bool { kind == "pie" || kind == "donut" }
    private var slices: [Double] { plot.names.indices.map { max(0, number(plot.series[0], $0) ?? 0) } }
    private func sliceColor(_ at: Int) -> Color { (plot.tints?.indices.contains(at) == true ? plot.tints![at] : plot.series[0].tint).color(colorScheme) }
    private func number(_ one: AppleUIChartPlot.Series, _ at: Int) -> Double? { one.values.indices.contains(at) ? one.values[at] : nil }

    var body: some View {
        let total = slices.reduce(0, +)
        VStack(alignment: .leading, spacing: 12) {
            // What was touched is read up here, where no finger covers it. Without a title its line is there beforehand, so nothing moves.
            if !title.isEmpty || !round {
                HStack(spacing: 10) {
                    Text(title).font(.subheadline.weight(.semibold)).frame(maxWidth: .infinity, alignment: .leading)
                    if let picked, !round, plot.names.indices.contains(picked) {
                        Text(plot.names[picked]).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                        ForEach(Array(plot.series.prefix(3).enumerated()), id: \.offset) { _, one in
                            if let value = number(one, picked) { mark(one.tint.color(colorScheme), plot.amount(value), strong: true) }
                        }
                    }
                }.frame(minHeight: 20)
            }
            if round {
                if total > 0 { ring(total: total) }
                else { AppleUIInlineErrorCaption(message: String(localized: "a2ui.chart.noPositiveValues", defaultValue: "Chart has no positive values to display.")) }
            } else {
                plane
            }
            if showLegend ?? (round || plot.series.count > 1), !round || total > 0 {
                AppleUIFlowLayout(spacing: 14, lineSpacing: 6) {
                    if round {
                        ForEach(Array(slices.enumerated()), id: \.offset) { at, value in
                            mark(sliceColor(at), "\(plot.names[at]): \(plot.amount(value)) (\(Int((value / total * 100).rounded()))%)")
                        }
                    } else if plot.series.count > 1 {
                        ForEach(Array(plot.series.enumerated()), id: \.offset) { _, one in mark(one.tint.color(colorScheme), one.name) }
                    }
                }
            }
            if !caption.isEmpty { Text(caption).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
        }
        .padding(16).frame(maxWidth: .infinity, alignment: .leading).appleUIRaisedCard(colorScheme: colorScheme)
    }

    private func mark(_ color: Color, _ text: String, strong: Bool = false) -> some View {
        HStack(spacing: 6) {
            Circle().fill(color).frame(width: 8, height: 8)
            Text(text).font(.caption.weight(strong ? .semibold : .regular).monospacedDigit()).foregroundStyle(strong ? AnyShapeStyle(.primary) : AnyShapeStyle(.secondary)).lineLimit(1)
        }
    }

    private func ring(total: Double) -> some View {
        Canvas { context, size in
            let thick = kind == "donut" ? size.width * 0.2 : size.width / 2, radius = size.width / 2 - thick / 2
            // A narrow gap between two slices, in degrees at half their depth.
            let gap: Double = slices.filter { $0 > 0 }.count > 1 ? 2 / Double(radius) * 180 / Double.pi : 0
            var at = -90.0
            for (index, value) in slices.enumerated() where value > 0 {
                let sweep = value / total * 360
                var arc = Path()
                arc.addArc(center: CGPoint(x: size.width / 2, y: size.height / 2), radius: radius, startAngle: .degrees(at + gap / 2), endAngle: .degrees(at + max(gap / 2 + 0.5, sweep - gap / 2)), clockwise: false)
                context.stroke(arc, with: .color(sliceColor(index)), lineWidth: thick)
                at += sweep
            }
            if kind == "donut" { context.draw(Text(plot.amount(total)).font(.headline).monospacedDigit(), at: CGPoint(x: size.width / 2, y: size.height / 2)) }
        }
        .frame(width: 164, height: 164).frame(maxWidth: .infinity)
        .accessibilityElement().accessibilityLabel(title).accessibilityValue(words)
    }

    private var words: String {
        plot.names.enumerated().map { at, name in "\(name): " + plot.series.compactMap { one in number(one, at).map { plot.amount($0) } }.joined(separator: ", ") }.joined(separator: "; ")
    }

    // MARK: Bars and lines

    private struct Plane {
        let left, top, bottom, width: CGFloat
        let count: Int
        let line: Bool
        var cell: CGFloat { (width - left) / CGFloat(max(1, count)) }
        func middle(_ at: Int) -> CGFloat {
            if !line { return left + cell * (CGFloat(at) + 0.5) }
            return count > 1 ? left + 6 + (width - left - 12) * CGFloat(at) / CGFloat(count - 1) : (left + width) / 2
        }
        func nearest(_ x: CGFloat) -> Int {
            let at = line && count > 1 ? ((x - left - 6) / ((width - left - 12) / CGFloat(count - 1))).rounded() : ((x - left) / cell).rounded(.down)
            return min(max(Int(at), 0), max(0, count - 1))
        }
    }
    private var small: Font { .caption2.monospacedDigit() }
    /// Its width in the small type. The scale only needs to know how far to stay clear of it.
    private func room(for text: String) -> CGFloat { text.unicodeScalars.reduce(0) { $0 + ($1.value >= 0x2E80 ? 11.5 : 6.6) } }

    private var plane: some View {
        let left = (plot.ticks.map { room(for: plot.amount($0)) }.max() ?? 0) + 8
        return Canvas { context, size in draw(&context, Plane(left: left, top: 18, bottom: size.height - 24, width: size.width, count: plot.names.count, line: kind == "line")) }
            .frame(height: 204)
            .contentShape(Rectangle())
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            #if os(macOS)
            .onContinuousHover(coordinateSpace: .local) { phase in
                if case .active(let point) = phase { picked = nearest(point.x, left) } else { picked = nil }
            }
            #else
            .onTapGesture(coordinateSpace: .local) { point in
                let at = nearest(point.x, left)
                picked = picked == at ? nil : at
            }
            #endif
            .accessibilityElement().accessibilityLabel(title).accessibilityValue(words)
    }

    private func nearest(_ x: CGFloat, _ left: CGFloat) -> Int {
        Plane(left: left, top: 0, bottom: 0, width: width, count: plot.names.count, line: kind == "line").nearest(x)
    }

    private func draw(_ context: inout GraphicsContext, _ plane: Plane) {
        let low = plot.ticks.first ?? 0, span = max((plot.ticks.last ?? 1) - low, .leastNonzeroMagnitude)
        func y(_ value: Double) -> CGFloat { plane.bottom - CGFloat((value - low) / span) * (plane.bottom - plane.top) }
        let muted = Color.secondary, grid = Color.primary.opacity(colorScheme == .dark ? 0.13 : 0.09)
        for tick in plot.ticks {
            var rule = Path(); rule.move(to: CGPoint(x: plane.left, y: y(tick))); rule.addLine(to: CGPoint(x: plane.width, y: y(tick)))
            context.stroke(rule, with: .color(tick == 0 ? Color.primary.opacity(0.18) : grid), style: StrokeStyle(lineWidth: 1, dash: tick == 0 ? [] : [4, 4]))
            context.draw(Text(plot.amount(tick)).font(small).foregroundStyle(muted), at: CGPoint(x: plane.left - 8, y: y(tick)), anchor: .trailing)
        }
        if let picked, picked < plane.count {
            if plane.line {
                var rule = Path(); rule.move(to: CGPoint(x: plane.middle(picked), y: plane.top)); rule.addLine(to: CGPoint(x: plane.middle(picked), y: plane.bottom))
                context.stroke(rule, with: .color(muted.opacity(0.5)), lineWidth: 1)
            } else {
                context.fill(Path(roundedRect: CGRect(x: plane.middle(picked) - plane.cell / 2, y: plane.top, width: plane.cell, height: plane.bottom - plane.top), cornerRadius: 6), with: .color(muted.opacity(0.10)))
            }
        }
        if plane.line { for one in plot.series { drawLine(&context, one, plane, y) } } else { drawBars(&context, plane, y) }

        // When the names do not fit side by side, only every second or third is written, and none leaves the picture.
        let names = plot.names.map { context.resolve(Text($0.count > 10 ? $0.prefix(9) + "…" : $0).font(small).foregroundStyle(muted)) }
        let widths = names.map { $0.measure(in: CGSize(width: 200, height: 20)).width }
        let step = max(1, Int((((widths.max() ?? 0) + 8) / max(plane.cell, 1)).rounded(.up)))
        var free: CGFloat = 0
        for at in stride(from: 0, to: names.count, by: step) {
            let x = min(max(plane.middle(at), widths[at] / 2), plane.width - widths[at] / 2)
            if x - widths[at] / 2 < free { continue }
            context.draw(names[at], at: CGPoint(x: x, y: plane.bottom + 7), anchor: .top)
            free = x + widths[at] / 2 + 6
        }
    }

    private func drawBars(_ context: inout GraphicsContext, _ plane: Plane, _ y: (Double) -> CGFloat) {
        let several = plot.series.count, gap: CGFloat = several > 1 ? 3 : 0
        let width = min(max((plane.cell - min(plane.cell * 0.4, 28) - gap * CGFloat(several - 1)) / CGFloat(several), 2), several > 1 ? 30 : 44)
        let labelled = several == 1 && plot.series[0].values.allSatisfy { $0.map { room(for: plot.amount($0)) < plane.cell } ?? true }
        for at in plot.names.indices {
            let start = plane.middle(at) - (width * CGFloat(several) + gap * CGFloat(several - 1)) / 2
            for (index, one) in plot.series.enumerated() {
                guard let value = number(one, at) else { continue }
                let edge = y(value), zero = y(0), up = value >= 0
                let bar = CGRect(x: start + CGFloat(index) * (width + gap), y: min(edge, zero), width: width, height: max(abs(edge - zero), value == 0 ? 0 : 2))
                let corner = min(6, width / 2), color = several == 1 ? sliceColor(at) : one.tint.color(colorScheme)
                let shape = UnevenRoundedRectangle(topLeadingRadius: up ? corner : 0, bottomLeadingRadius: up ? 0 : corner, bottomTrailingRadius: up ? 0 : corner, topTrailingRadius: up ? corner : 0, style: .continuous).path(in: bar)
                context.fill(shape, with: .linearGradient(Gradient(colors: [color, color.opacity(0.78)]), startPoint: CGPoint(x: 0, y: bar.minY), endPoint: CGPoint(x: 0, y: bar.maxY)))
                if labelled {
                    context.draw(Text(plot.amount(value)).font(picked == at ? small.weight(.semibold) : small).foregroundStyle(picked == at ? Color.primary : Color.secondary),
                                 at: CGPoint(x: bar.midX, y: up ? bar.minY - 3 : bar.maxY + 3), anchor: up ? .bottom : .top)
                }
            }
        }
    }

    private func drawLine(_ context: inout GraphicsContext, _ one: AppleUIChartPlot.Series, _ plane: Plane, _ y: (Double) -> CGFloat) {
        let color = one.tint.color(colorScheme)
        let points = one.values.enumerated().compactMap { at, value in value.map { CGPoint(x: plane.middle(at), y: y($0)) } }
        if let first = points.first, let last = points.last, points.count > 1 {
            var line = Path(); line.addLines(points)
            if plot.series.count == 1 {
                var area = line; area.addLine(to: CGPoint(x: last.x, y: y(0))); area.addLine(to: CGPoint(x: first.x, y: y(0))); area.closeSubpath()
                context.fill(area, with: .linearGradient(Gradient(colors: [color.opacity(0.20), color.opacity(0.01)]), startPoint: CGPoint(x: 0, y: points.map(\.y).min() ?? plane.top), endPoint: CGPoint(x: 0, y: y(0))))
            }
            context.stroke(line, with: .color(color), style: StrokeStyle(lineWidth: 2.25, lineCap: .round, lineJoin: .round))
        }
        guard points.count <= 24 else { return }
        for point in points {
            context.fill(Path(ellipseIn: CGRect(x: point.x - 5, y: point.y - 5, width: 10, height: 10)), with: .color(Color("NolaSurfaceRaised")))
            context.fill(Path(ellipseIn: CGRect(x: point.x - 3.75, y: point.y - 3.75, width: 7.5, height: 7.5)), with: .color(color))
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// Shared iOS/macOS renderer for Core-resolved component instances.
import SwiftUI

private let appleUIWaveRevealComponents: Set<String> = [
    "Row", "Metric", "Badge", "Callout", "Table", "Chart", "Progress", "Accordion", "ChoicePicker", "TextField", "Button", "Divider"
]
private let appleUIInteractiveComponents: Set<String> = ["TextField", "CheckBox", "Slider", "ChoicePicker", "DateTimeInput"]

struct AppleUINodeView<JSON: JournalJSONValue>: View {
    let id: String
    let snapshot: AppleUISnapshot<JSON>
    let value: (String, String, JSON?) -> JSON?
    let edit: (String, String, JSON) -> Void
    let dispatch: (AppleUIActionReference) -> Void
    let present: (String) -> Void
    var depth = 0
    var presentationOnly = false
    var isStreaming = false
    var staggerIndex = 0
    var onTextFocusChanged: (String, Bool) -> Void = { _, _ in }
    @State private var selectedTab = 0
    @State private var numericDraft: String?
    @FocusState private var textFocused: Bool
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.appleStreamingRevealMode) private var streamingRevealMode
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    private var fontScale: CGFloat { (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier }
    private var isStreamingActive: Bool { isStreaming || streamingRevealMode == .appendOnly || streamingRevealMode == .newBlock }
    var body: some View {
        if depth <= 32, let node = snapshot.nodes[id] {
            let content = VStack(alignment: .leading, spacing: 6) {
                component(node)
                let nonEmptyErrors = node.validation_errors.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
                ForEach(Array(nonEmptyErrors.enumerated()), id: \.offset) { _, message in AppleUIInlineErrorCaption(message: message) }
            }
            .disabled(snapshot.phase != .ready || scalar(node.props["disabled"], as: Bool.self) == true)
            if !presentationOnly && isStreamingActive && appleUIWaveRevealComponents.contains(node.component) {
                content.modifier(AppleUIWaveRevealModifier(active: true, staggerIndex: staggerIndex))
            } else { content }
        }
    }
    @ViewBuilder private func component(_ node: AppleUINode<JSON>) -> some View {
        if presentationOnly && appleUIInteractiveComponents.contains(node.component) {
            Text(label(node))
        } else {
            switch node.component {
            case "Text":
                if let rawProp = node.props["text"], !rawProp.journalIsNull, rawProp.journalString == nil {
                    AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidText", defaultValue: "Text content could not be displayed."))
                } else {
                    let rawText = node.props["text"]?.journalString ?? ""
                    let variant = node.props["variant"]?.journalString
                    let fontWeight = textFontWeight(node.props["weight"]?.journalString)
                    let secondary = ["subtitle", "caption"].contains(variant?.lowercased() ?? "")
                    let lineSpacing = textLineSpacing(variant)
                    if presentationOnly {
                        // The enclosing button owns contrast for its entire label,
                        // including a Text node nested inside a Row or Column.
                        appleUIButtonText(rawText).font(textFont(variant)).fontWeight(fontWeight).lineSpacing(lineSpacing)
                    } else if !isStreamingActive {
                        Text(appleUIMarkdownAttributed(rawText)).font(textFont(variant)).fontWeight(fontWeight).lineSpacing(lineSpacing)
                            .foregroundStyle(secondary ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary))
                            .tint(Color("AccentColor")).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        let attributed = appleUIMarkdownAttributed(rawText)
                        AppleStreamingInlineText(renderedText: String(attributed.characters), streaming: true) { appleUIMarkdownText(attributed, reveals: $0) }
                            .font(textFont(variant)).fontWeight(fontWeight).lineSpacing(lineSpacing)
                            .foregroundStyle(secondary ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary))
                            .tint(Color("AccentColor")).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            case "Icon":
                AppleUIIconView(name: node.props["name"]?.journalString, svgPath: node.props["name"]?.journalObject?["svgPath"]?.journalString,
                                label: node.props["ariaLabel"]?.journalString ?? node.props["name"]?.journalString ?? String(localized: "Icon"))
            case "Row", "Column", "List":
                let isRow = node.component == "Row"
                let childIDs = node.slots["children"] ?? []
                let isStretchableRow = isRow && !childIDs.isEmpty && childIDs.allSatisfy {
                    guard let c = snapshot.nodes[$0]?.component else { return false }; return c == "Metric" || c == "Card"
                }
                AppleUIAxisLayout(
                    horizontal: isRow || (node.component == "List" && node.props["direction"]?.journalString == "horizontal"),
                    justify: node.props["justify"]?.journalString ?? "start",
                    align: node.props["align"]?.journalString ?? (isRow ? (isStretchableRow ? "stretch" : "center") : "stretch"),
                    spacing: layoutGap(node.props["gap"])
                ) { children(node, "children", weighted: node.component != "List") }
            case "Card":
                let slotName = (node.slots["child"]?.isEmpty == false) ? "child" : "children"
                let shape = RoundedRectangle(cornerRadius: depth == 0 ? 16 : 12, style: .continuous)
                VStack(alignment: .leading, spacing: depth == 0 ? 12 : 10) { children(node, slotName) }
                    .padding(depth == 0 ? 18 : 14).frame(maxWidth: .infinity, alignment: .leading)
                    .background(shape.fill(Color(depth == 0 ? "NolaSurface" : "NolaSurfaceRaised"))
                        .shadow(color: depth == 0 ? appleUICardShadow(colorScheme) : .clear, radius: (depth == 0 && colorScheme != .dark) ? 6 : 0, y: (depth == 0 && colorScheme != .dark) ? 2 : 0))
                    .overlay(shape.strokeBorder(appleUICardBorder(colorScheme), lineWidth: 1))
            case "Divider":
                Divider().padding(.vertical, 4)
            case "Button":
                if presentationOnly { children(node, "child", presentationOnly: true) }
                else {
                    let variant = node.props["variant"]?.journalString ?? "default"
                    Button { if let action = node.actions["action"] { dispatch(action) } } label: {
                        children(node, "child", presentationOnly: true).allowsHitTesting(false)
                            .frame(maxWidth: .infinity, minHeight: variant == "primary" ? primaryButtonMinHeight : controlHeight)
                    }
                    .buttonStyle(AppleUIButtonStyle(variant: variant, fontScale: fontScale))
                    .padding(.top, variant == "primary" ? 4 : 0)
                    .accessibilityIdentifier("a2ui.action.\(node.component_id)")
                    .disabled(node.actions["action"] == nil || !node.validation_errors.isEmpty)
                }
            case "TextField":
                let labelText = label(node), placeholder = node.props["placeholder"]?.journalString ?? "", variant = node.props["variant"]?.journalString
                VStack(alignment: .leading, spacing: 8) {
                    if !labelText.isEmpty {
                        Text(labelText).font(fieldLabelFont).foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.86) : Color.primary)
                            .contentShape(Rectangle()).onTapGesture { textFocused = true }
                    }
                    Group {
                        if variant == "obscured" { SecureField(placeholder, text: binding(node, default: "")) }
                        else if variant == "number" { TextField(placeholder, text: numericBinding(node)).modifier(AppleUINumericInput(enabled: true)) }
                        else if variant == "longText" { TextField(placeholder, text: binding(node, default: ""), axis: .vertical).lineLimit(3...6).modifier(AppleUINumericInput(enabled: false)) }
                        else { TextField(placeholder, text: binding(node, default: ""), axis: .horizontal).modifier(AppleUINumericInput(enabled: false)) }
                    }
                    .modifier(AppleUITextFieldSurface(isFocused: textFocused, fontScale: fontScale))
                    .focused($textFocused).accessibilityIdentifier("a2ui.field.\(node.component_id)")
                }
                .frame(minHeight: controlHeight).disabled(node.bindings["value"] == nil)
                .onChange(of: textFocused) { _, focused in if !focused { numericDraft = nil }; onTextFocusChanged(id, focused) }
                .onChange(of: snapshot.revision) { _, _ in if !textFocused { numericDraft = nil } }
                .onDisappear { onTextFocusChanged(id, false) }
            case "CheckBox":
                Toggle(isOn: binding(node, default: false)) { Text(label(node)).font(textFont(nil)).lineSpacing(3) }
                    .tint(Color("NolaSuccess")).frame(minHeight: controlHeight).contentShape(Rectangle()).disabled(node.bindings["value"] == nil)
            case "Slider":
                let minimum = scalar(node.props["min"], as: Double.self) ?? 0, maximum = scalar(node.props["max"], as: Double.self) ?? 100
                if minimum.isFinite, maximum.isFinite, minimum < maximum {
                    let steps = scalar(node.props["steps"], as: Double.self) ?? 0
                    let rawValue = scalar(value(id, "value", node.props["value"]), as: Double.self) ?? minimum
                    let currentValue = rawValue.isFinite ? rawValue : minimum
                    let formattedValue = (currentValue.rounded() == currentValue ? Int(exactly: currentValue.rounded()).map(String.init) : nil) ?? String(format: "%.1f", currentValue)
                    let step = (steps.isFinite && steps > 0) ? (maximum - minimum) / steps : 0
                    let sliderLabel = label(node), tint = appleUISemanticToneColors(tone: "accent", colorScheme: colorScheme).solid
                    VStack(alignment: .leading, spacing: 8) {
                        if !sliderLabel.isEmpty {
                            HStack { Text(sliderLabel).font(fieldLabelFont); Spacer(); Text(formattedValue).font(.subheadline.monospacedDigit()).foregroundStyle(.secondary) }
                        }
                        if step.isFinite, step > 0 { Slider(value: binding(node, default: minimum), in: minimum...maximum, step: step).tint(tint) }
                        else { Slider(value: binding(node, default: minimum), in: minimum...maximum).tint(tint) }
                    }.accessibilityLabel(sliderLabel).frame(minHeight: controlHeight).disabled(node.bindings["value"] == nil)
                }
            case "ChoicePicker":
                let labelText = label(node), rawCurrent = value(id, "value", node.props["value"])
                let isMultiple = node.props["variant"]?.journalString == "multipleSelection"
                let selectedValues: [JSON] = rawCurrent?.journalArray ?? (rawCurrent.flatMap { $0.journalIsNull ? nil : [$0] } ?? [])
                let expectsArray = isMultiple || node.props["value"]?.journalArray != nil || rawCurrent?.journalArray != nil
                VStack(alignment: .leading, spacing: 8) {
                    if !labelText.isEmpty { Text(labelText).font(fieldLabelFont).foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.86) : Color.primary) }
                    AppleUIFlowLayout(spacing: 8, lineSpacing: 8) {
                        ForEach(Array((node.props["options"]?.journalArray ?? []).enumerated()), id: \.offset) { _, option in
                            if let fields = option.journalObject, let optionValue = fields["value"] {
                                let isSelected = selectedValues.contains(optionValue)
                                Button {
                                    if isMultiple {
                                        var next = selectedValues
                                        if let idx = next.firstIndex(of: optionValue) { next.remove(at: idx) } else { next.append(optionValue) }
                                        if let encoded = encode(next) { edit(id, "value", encoded) }
                                    } else if expectsArray { if let encoded = encode([optionValue]) { edit(id, "value", encoded) } }
                                    else { edit(id, "value", optionValue) }
                                } label: {
                                    HStack(spacing: 5) {
                                        if isSelected { Image(systemName: "checkmark").font(.caption2.weight(.bold)) }
                                        Text(fields["label"]?.journalString ?? displayString(optionValue))
                                            .font(.system(size: 13 * fontScale, weight: isSelected ? .semibold : .medium)).lineLimit(1)
                                    }
                                }
                                .buttonStyle(AppleUIChoiceOptionButtonStyle(isSelected: isSelected))
                                .accessibilityAddTraits(isSelected ? .isSelected : []).disabled(node.bindings["value"] == nil)
                            }
                        }
                    }
                }
            case "DateTimeInput":
                AppleUIDateInput(label: label(node), rawValue: value(id, "value", node.props["value"])?.journalString ?? "",
                    enableDate: scalar(node.props["enableDate"], as: Bool.self) ?? false, enableTime: scalar(node.props["enableTime"], as: Bool.self) ?? false,
                    minimum: node.props["min"]?.journalString, maximum: node.props["max"]?.journalString,
                    changed: { if let encoded = encode($0) { edit(id, "value", encoded) } })
                    .frame(minHeight: controlHeight).disabled(node.bindings["value"] == nil)
            case "Tabs":
                let titles = node.props["tab_titles"]?.journalArray?.compactMap(\.journalString) ?? []
                let pickerLabel = label(node).isEmpty ? String(localized: "a2ui.tabs", defaultValue: "Tabs") : label(node)
                let maxTabIndex = max(1, titles.count) - 1, clampedTab = min(max(selectedTab, 0), maxTabIndex)
                let tabSelection = Binding<Int>(get: { min(max(selectedTab, 0), maxTabIndex) }, set: { selectedTab = min(max($0, 0), maxTabIndex) })
                VStack(alignment: .leading, spacing: 12) {
                    if !titles.isEmpty {
                        let picker = Picker(pickerLabel, selection: tabSelection) {
                            ForEach(Array(titles.enumerated()), id: \.offset) { Text($1).tag($0) }
                        }.accessibilityLabel(pickerLabel)
                        if titles.count <= 5 { picker.pickerStyle(.segmented).labelsHidden() } else { picker.pickerStyle(.menu) }
                    }
                    children(node, "tab:\(clampedTab)")
                }.onChange(of: titles.count) { _, newCount in
                    let clamped = min(max(selectedTab, 0), max(1, newCount) - 1)
                    if selectedTab != clamped { selectedTab = clamped }
                }
            case "Modal":
                if presentationOnly { children(node, "trigger", presentationOnly: true) }
                else {
                    Button { present(id) } label: {
                        children(node, "trigger", presentationOnly: true)
                            .foregroundStyle(colorScheme == .dark ? Color.white : Color.primary)
                            .allowsHitTesting(false).frame(minHeight: controlHeight).contentShape(Rectangle())
                    }.buttonStyle(.plain)
                }
            case "Table":
                let rawColumns = node.props["columns"] ?? node.props["headers"] ?? node.props["header"] ?? node.props["cols"]
                let resolvedColumns: [AppleUITableColumn] = parseTableColumns(rawColumns).flatMap { $0.isEmpty ? nil : $0 }
                    ?? (node.props["rows"]?.journalArray?.first?.journalObject?.keys.sorted().map {
                        AppleUITableColumn(key: $0, label: $0, align: "leading", sortable: true)
                    } ?? [])
                if !resolvedColumns.isEmpty {
                    AppleUITableView(
                        columns: resolvedColumns, rows: parseTableRows(node.props["rows"], columns: resolvedColumns),
                        sortable: scalar(node.props["sortable"], as: Bool.self) ?? true,
                        searchable: scalar(node.props["searchable"], as: Bool.self) ?? false,
                        compact: scalar(node.props["compact"], as: Bool.self) ?? false,
                        caption: node.props["caption"]?.journalString ?? node.props["title"]?.journalString,
                        isStreaming: isStreamingActive, fontScale: fontScale
                    ).id(node.instance_id)
                } else { AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidTable", defaultValue: "Table columns are missing or invalid.")) }
            case "Chart":
                let chartType = node.props["chartType"]?.journalString ?? "bar"
                if let series = parseChartSeries(node.props["series"], labels: node.props["labels"], values: node.props["values"]), !series.isEmpty {
                    AppleUIChartView(chartType: chartType, title: node.props["title"]?.journalString, series: series,
                                     unit: node.props["unit"]?.journalString, showLegend: scalar(node.props["showLegend"], as: Bool.self) ?? (chartType == "pie" || chartType == "donut"))
                } else { AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidChart", defaultValue: "Chart series data is missing or invalid.")) }
            case "Metric":
                let metricLabel = node.props["label"]?.journalString ?? "", metricValue = displayString(node.props["value"])
                if metricLabel.isEmpty && metricValue.isEmpty {
                    AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidMetric", defaultValue: "Metric value is missing."))
                } else {
                    AppleUIMetricView(label: metricLabel, value: metricValue, delta: node.props["delta"].map { displayString($0) },
                                      trend: node.props["trend"]?.journalString ?? "neutral", caption: node.props["caption"]?.journalString)
                }
            case "Badge":
                let badgeText = displayString(node.props["text"])
                if badgeText.isEmpty { AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidBadge", defaultValue: "Badge text is missing.")) }
                else { AppleUIBadgeView(text: badgeText, tone: node.props["tone"]?.journalString ?? "neutral") }
            case "Progress":
                let rawMax = numericDouble(node.props["max"]) ?? 100
                if let val = numericDouble(node.props["value"]), val.isFinite, rawMax.isFinite, rawMax > 0 {
                    AppleUIProgressView(value: val, maxValue: rawMax, label: node.props["label"]?.journalString,
                                        showPercent: scalar(node.props["showPercent"], as: Bool.self) ?? true, tone: node.props["tone"]?.journalString ?? "accent")
                } else { AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidProgress", defaultValue: "Progress value is invalid.")) }
            case "Accordion":
                let title = node.props["title"]?.journalString ?? label(node)
                let slotName = (node.slots["child"]?.isEmpty == false) ? "child" : "children"
                AppleUIAccordionView(title: title.isEmpty ? String(localized: "a2ui.accordion.details", defaultValue: "Details") : title,
                                     subtitle: node.props["subtitle"]?.journalString,
                                     defaultExpanded: scalar(node.props["defaultExpanded"], as: Bool.self) ?? false, fontScale: fontScale) {
                    VStack(alignment: .leading, spacing: 10) { children(node, slotName) }
                }.id(node.instance_id)
            case "Callout":
                let calloutTitle = node.props["title"]?.journalString, calloutText = node.props["text"]?.journalString ?? ""
                if (calloutTitle ?? "").isEmpty && calloutText.isEmpty {
                    AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidCallout", defaultValue: "Callout content is missing."))
                } else { AppleUICalloutView(title: calloutTitle, text: calloutText, tone: node.props["tone"]?.journalString ?? "info", fontScale: fontScale) }
            default:
                Text("\(String(localized: "a2ui.component.unsupported", defaultValue: "Component unavailable:")) \(node.component)").foregroundStyle(.secondary)
            }
        }
    }
    private func children(_ node: AppleUINode<JSON>, _ slot: String, presentationOnly labelOnly: Bool = false, weighted: Bool = false) -> some View {
        let childIDs = node.slots[slot] ?? []
        let equalizeRowChildren = weighted && node.component == "Row" && !childIDs.isEmpty
            && childIDs.allSatisfy { let c = snapshot.nodes[$0]?.component; return c == "Metric" || c == "Card" }
            && !childIDs.contains { (scalar(snapshot.nodes[$0]?.props["weight"], as: Double.self) ?? 0) > 0 }
        return ForEach(Array(childIDs.enumerated()), id: \.element) { index, child in
            let explicitWeight = scalar(snapshot.nodes[child]?.props["weight"], as: Double.self) ?? 0
            AnyView(AppleUINodeView(id: child, snapshot: snapshot, value: value, edit: edit, dispatch: dispatch, present: present,
                depth: depth + 1, presentationOnly: presentationOnly || labelOnly,
                isStreaming: isStreamingActive, staggerIndex: index, onTextFocusChanged: onTextFocusChanged))
                .layoutValue(key: AppleUIChildWeight.self, value: weighted ? (equalizeRowChildren ? 1 : CGFloat(explicitWeight)) : 0)
        }
    }
    private func binding<T: Codable>(_ node: AppleUINode<JSON>, default fallback: T) -> Binding<T> {
        Binding(get: { scalar(value(id, "value", node.props["value"]), as: T.self) ?? fallback },
                set: { if let encoded = encode($0) { edit(id, "value", encoded) } })
    }
    private func numericBinding(_ node: AppleUINode<JSON>) -> Binding<String> {
        Binding(
            get: {
                if let numericDraft { return numericDraft }
                let current = value(id, "value", node.props["value"])
                if let str = scalar(current, as: String.self) { return str }
                if let intVal = scalar(current, as: Int64.self) { return String(intVal) }
                if let d = scalar(current, as: Double.self) {
                    return (d.isFinite && d.truncatingRemainder(dividingBy: 1) == 0 && d >= Double(Int64.min) && d <= Double(Int64.max)) ? String(Int64(d)) : String(d)
                }
                return ""
            },
            set: { newValue in
                numericDraft = newValue
                let trimmed = newValue.trimmingCharacters(in: .whitespacesAndNewlines)
                if trimmed.isEmpty { if let e = encode("") { edit(id, "value", e) } }
                else if let i = Int64(trimmed), let e = encode(i) { edit(id, "value", e) }
                else if let d = Self.parseNumeric(trimmed), d.isFinite, let e = encode(d) { edit(id, "value", e) }
                else if let e = encode(newValue) { edit(id, "value", e) }
            }
        )
    }
    private static func parseNumeric(_ text: String) -> Double? {
        if let direct = Double(text) { return direct }
        let scanner = Scanner(string: text); scanner.locale = Locale.current
        if let decimal = scanner.scanDecimal(), scanner.isAtEnd { return NSDecimalNumber(decimal: decimal).doubleValue }
        return nil
    }
    private func encode<T: Encodable>(_ value: T) -> JSON? {
        guard let data = try? AppleJSONCodec.encoder.encode(value) else { return nil }
        return try? AppleJSONCodec.decoder.decode(JSON.self, from: data)
    }
    private func scalar<T: Decodable>(_ value: JSON?, as type: T.Type) -> T? {
        guard let value, !value.journalIsNull else { return nil }
        if type == String.self { return value.journalString as? T }
        if type == Bool.self { return value.journalBool as? T }
        if type == Double.self { return value.journalDouble as? T }
        if type == Int64.self { return value.journalInt64 as? T }
        guard let data = try? AppleJSONCodec.encoder.encode(value) else { return nil }
        return try? AppleJSONCodec.decoder.decode(type, from: data)
    }
    private func numericDouble(_ value: JSON?) -> Double? {
        guard let value, !value.journalIsNull else { return nil }
        if let d = value.journalDouble, d.isFinite { return d }
        if let s = value.journalString?.trimmingCharacters(in: .whitespacesAndNewlines), let d = Double(s), d.isFinite { return d }
        return nil
    }
    private func displayString(_ value: JSON?) -> String {
        guard let value, !value.journalIsNull else { return "" }
        if let s = value.journalString { return s }
        if let b = value.journalBool { return b ? "true" : "false" }
        if let i = value.journalInt64 { return String(i) }
        if let d = value.journalDouble, d.isFinite {
            return (d.truncatingRemainder(dividingBy: 1) == 0 && d >= Double(Int64.min) && d <= Double(Int64.max)) ? String(Int64(d)) : String(format: "%g", d)
        }
        return ""
    }
    private func parseTableColumns(_ value: JSON?) -> [AppleUITableColumn]? {
        guard let array = value?.journalArray else { return nil }
        var seenKeys = Set<String>()
        return array.enumerated().compactMap { index, item in
            func uniqueKey(_ base: String) -> String {
                var candidate = base
                var suffix = 2
                while !seenKeys.insert(candidate).inserted {
                    candidate = "\(base)_\(suffix)"
                    suffix += 1
                }
                return candidate
            }
            if let obj = item.journalObject {
                let rawKey = ["key", "dataIndex", "accessorKey", "accessor", "field", "id", "name", "label", "title", "header"]
                    .lazy.compactMap { obj[$0]?.journalString }.first ?? "col_\(index)"
                let key = uniqueKey(rawKey)
                let label = ["label", "title", "header", "name"].lazy.compactMap { obj[$0]?.journalString }.first ?? rawKey
                return AppleUITableColumn(key: key, label: label, align: obj["align"]?.journalString ?? "leading", sortable: scalar(obj["sortable"], as: Bool.self) ?? true)
            }
            if let str = item.journalString, !str.isEmpty {
                return AppleUITableColumn(key: uniqueKey(str), label: str, align: "leading", sortable: true)
            }
            return nil
        }
    }
    private func parseTableRows(_ value: JSON?, columns: [AppleUITableColumn]) -> [AppleUITableRow] {
        guard let array = value?.journalArray else { return [] }
        return array.enumerated().compactMap { index, item in
            if let obj = item.journalObject {
                return AppleUITableRow(id: index, cells: Dictionary(columns.map { ($0.key, AppleUITableCell(text: displayString(obj[$0.key]), numericValue: numericDouble(obj[$0.key]))) }, uniquingKeysWith: { first, _ in first }))
            }
            if let rowArr = item.journalArray {
                return AppleUITableRow(id: index, cells: Dictionary(columns.enumerated().map { colIdx, col in
                    let raw = colIdx < rowArr.count ? rowArr[colIdx] : nil
                    return (col.key, AppleUITableCell(text: displayString(raw), numericValue: numericDouble(raw)))
                }, uniquingKeysWith: { first, _ in first }))
            }
            return nil
        }
    }
    private func parseChartSeries(_ value: JSON?, labels: JSON? = nil, values: JSON? = nil) -> [AppleUIChartDatum]? {
        if let array = value?.journalArray {
            let items: [AppleUIChartDatum] = array.enumerated().compactMap { idx, item in
                guard let obj = item.journalObject, let num = numericDouble(obj["value"]), num.isFinite else { return nil }
                return AppleUIChartDatum(id: idx, label: obj["label"]?.journalString ?? "#\(idx + 1)", value: num, colorSpec: obj["color"]?.journalString)
            }
            if !items.isEmpty { return items }
        }
        if let valueArray = values?.journalArray, !valueArray.isEmpty {
            let labelArray = labels?.journalArray ?? []
            let items: [AppleUIChartDatum] = valueArray.enumerated().compactMap { idx, rawVal in
                guard let num = numericDouble(rawVal), num.isFinite else { return nil }
                let rawLabel = idx < labelArray.count ? displayString(labelArray[idx]) : ""
                return AppleUIChartDatum(id: idx, label: rawLabel.isEmpty ? "#\(idx + 1)" : rawLabel, value: num, colorSpec: nil)
            }
            if !items.isEmpty { return items }
        }
        return nil
    }
    private func label(_ node: AppleUINode<JSON>) -> String { node.props["label"]?.journalString ?? node.props["ariaLabel"]?.journalString ?? "" }
    private func textFont(_ variant: String?) -> Font {
        #if os(macOS)
        let d: CGFloat = 0
        #else
        let d: CGFloat = 1
        #endif
        switch variant?.lowercased() {
        case "h1": return .system(size: (21 + d) * fontScale, weight: .bold)
        case "title", "h2": return .system(size: (17.5 + d) * fontScale, weight: .semibold)
        case "heading", "h3": return .system(size: (15.5 + d) * fontScale, weight: .semibold)
        case "h4", "h5", "h6": return .system(size: (14.5 + d) * fontScale, weight: .semibold)
        case "subtitle": return .system(size: (13.5 + d * 0.5) * fontScale, weight: .regular)
        case "caption": return .system(size: (12.5 + d * 0.5) * fontScale, weight: .regular)
        default: return .system(size: (14 + d) * fontScale, weight: .regular)
        }
    }
    private func textLineSpacing(_ variant: String?) -> CGFloat {
        switch variant?.lowercased() {
        case "h1", "title", "h2", "heading", "h3", "h4", "h5", "h6": 2.5
        case "subtitle", "caption": 3.5
        default: 5
        }
    }
    private var fieldLabelFont: Font {
        #if os(macOS)
        .system(size: 13.5 * fontScale, weight: .medium)
        #else
        .system(size: 15 * fontScale, weight: .medium)
        #endif
    }
    private var primaryButtonMinHeight: CGFloat {
        #if os(iOS)
        44
        #else
        38
        #endif
    }
    private var controlHeight: CGFloat {
        #if os(iOS)
        44
        #else
        28
        #endif
    }
    private func textFontWeight(_ weight: String?) -> Font.Weight? {
        switch weight?.lowercased() {
        case "bold": .bold
        case "semibold": .semibold
        case "medium": .medium
        case "regular": .regular
        case "light": .light
        default: nil
        }
    }
    private func layoutGap(_ value: JSON?) -> CGFloat {
        guard let value, !value.journalIsNull else { return 12 }
        if let str = value.journalString?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            switch str {
            case "none": return 0; case "xs": return 6; case "sm": return 8
            case "md": return 14; case "lg": return 20; case "xl": return 26
            default: return Double(str).flatMap { $0.isFinite ? CGFloat(min(max($0, 0), 64)) : nil } ?? 12
            }
        }
        return numericDouble(value).map { CGFloat(min(max($0, 0), 64)) } ?? 12
    }
}

private struct AppleUIButtonStyle: ButtonStyle {
    let variant: String; var fontScale: CGFloat = 1
    @Environment(\.isEnabled) private var isEnabled
    func makeBody(configuration: Configuration) -> some View {
        AppleUIButtonBody(label: configuration.label, variant: variant, fontScale: fontScale, isPressed: configuration.isPressed, isEnabled: isEnabled)
    }
}

private struct AppleUIButtonBody<Label: View>: View {
    let label: Label; let variant: String; var fontScale: CGFloat = 1; let isPressed: Bool; let isEnabled: Bool
    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false
    private var isDestructive: Bool { variant == "destructive" || variant == "danger" }
    private var foregroundColor: Color {
        variant == "primary" ? Color("NolaOnAccent") : (isDestructive ? Color("NolaDanger") : (variant == "borderless" ? Color("AccentColor") : .primary))
    }
    private var fillColor: Color {
        let p = isEnabled && isPressed, h = isEnabled && isHovered
        if variant == "primary" { return Color("AccentColor").opacity(p ? 0.82 : (h ? 0.90 : 1)) }
        if isDestructive { return Color("NolaDanger").opacity(colorScheme == .dark ? (p ? 0.24 : (h ? 0.18 : 0.12)) : (p ? 0.18 : (h ? 0.13 : 0.08))) }
        if variant == "borderless" { return p ? Color.primary.opacity(0.10) : (h ? Color.primary.opacity(0.06) : .clear) }
        if colorScheme == .dark { return Color.primary.opacity(p ? 0.15 : (h ? 0.12 : 0.08)) }
        return Color.black.opacity(p ? 0.10 : (h ? 0.08 : 0.05))
    }
    private var borderColor: Color {
        (variant == "primary" || variant == "borderless") ? .clear : (isDestructive ? Color("NolaDanger").opacity(isEnabled && isHovered ? 0.45 : 0.30) : Color("NolaDivider"))
    }
    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        label.font(.system(size: 14 * fontScale, weight: (variant == "primary" || isDestructive) ? .semibold : .medium))
            .foregroundStyle(foregroundColor).padding(.horizontal, 14).padding(.vertical, 8)
            .background(shape.fill(fillColor)).overlay(shape.strokeBorder(borderColor, lineWidth: 1))
            .contentShape(shape).opacity(isEnabled ? 1 : 0.45)
            .onHover { isHovered = isEnabled && $0 }.onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .animation(.easeOut(duration: 0.12), value: isHovered).animation(.easeOut(duration: 0.10), value: isPressed)
    }
}

private struct AppleUIFlowLayout: Layout {
    var spacing: CGFloat = 8; var lineSpacing: CGFloat = 8
    private struct Row { var items: [(index: Int, size: CGSize)] = []; var width: CGFloat = 0; var height: CGFloat = 0 }
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxWidth = (proposal.width?.isFinite == true && proposal.width! > 0) ? proposal.width! : CGFloat.infinity
        let rows = computeRows(maxWidth: maxWidth, subviews: subviews)
        let totalHeight = rows.enumerated().reduce(CGFloat(0)) { $0 + $1.element.height + ($1.offset > 0 ? lineSpacing : 0) }
        return CGSize(width: maxWidth.isFinite ? maxWidth : (rows.map(\.width).max() ?? 0), height: totalHeight)
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in computeRows(maxWidth: bounds.width > 0 ? bounds.width : .infinity, subviews: subviews) {
            var x = bounds.minX
            for item in row.items {
                subviews[item.index].place(at: CGPoint(x: x, y: y + (row.height - item.size.height) / 2), anchor: .topLeading,
                                           proposal: ProposedViewSize(width: item.size.width, height: item.size.height))
                x += item.size.width + spacing
            }
            y += row.height + lineSpacing
        }
    }
    private func computeRows(maxWidth: CGFloat, subviews: Subviews) -> [Row] {
        guard !subviews.isEmpty else { return [] }
        let childProposal = ProposedViewSize(width: maxWidth.isFinite ? maxWidth : nil, height: nil)
        var rows: [Row] = [], current = Row()
        for (index, subview) in subviews.enumerated() {
            let measured = subview.sizeThatFits(childProposal)
            let size = CGSize(width: maxWidth.isFinite ? min(measured.width, maxWidth) : measured.width, height: measured.height)
            if !current.items.isEmpty && current.width + spacing + size.width > maxWidth { rows.append(current); current = Row() }
            if !current.items.isEmpty { current.width += spacing }
            current.items.append((index, size)); current.width += size.width; current.height = max(current.height, size.height)
        }
        if !current.items.isEmpty { rows.append(current) }
        return rows
    }
}

private struct AppleUIChoiceOptionButtonStyle: ButtonStyle {
    let isSelected: Bool
    @Environment(\.isEnabled) private var isEnabled
    func makeBody(configuration: Configuration) -> some View {
        AppleUIChoiceOptionButtonBody(label: configuration.label, isSelected: isSelected, isPressed: configuration.isPressed, isEnabled: isEnabled)
    }
}

private struct AppleUIChoiceOptionButtonBody<Label: View>: View {
    let label: Label; let isSelected: Bool; let isPressed: Bool; let isEnabled: Bool
    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false
    private var accent: AppleUISemanticToneColors { appleUISemanticToneColors(tone: "accent", colorScheme: colorScheme) }
    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        let p = isEnabled && isPressed, h = isEnabled && isHovered, dark = colorScheme == .dark
        let fill: Color = isSelected
            ? accent.solid.opacity(dark ? (p ? 0.28 : (h ? 0.22 : 0.16)) : (p ? 0.18 : (h ? 0.14 : 0.10)))
            : (dark ? Color.white.opacity(p ? 0.11 : (h ? 0.08 : 0.045)) : Color.black.opacity(p ? 0.075 : (h ? 0.05 : 0.025)))
        label.foregroundStyle(isSelected ? accent.foreground : (dark ? Color.white.opacity(0.90) : Color.primary))
            .padding(.horizontal, 12).padding(.vertical, 7)
            .background(shape.fill(fill))
            .overlay(shape.strokeBorder(isSelected ? accent.solid.opacity(dark ? 0.72 : 0.65) : appleUICardBorder(colorScheme), lineWidth: isSelected ? 1.25 : 1))
            .contentShape(shape).opacity(isEnabled ? 1 : 0.45)
            .onHover { isHovered = isEnabled && $0 }.onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .animation(.easeOut(duration: 0.12), value: isHovered).animation(.easeOut(duration: 0.10), value: isPressed)
    }
}

private struct AppleUITextFieldSurface: ViewModifier {
    var isFocused = false; var fontScale: CGFloat = 1
    @Environment(\.colorScheme) private var colorScheme
    @ViewBuilder func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        let border = isFocused ? appleUISemanticToneColors(tone: "accent", colorScheme: colorScheme).solid.opacity(0.75) : appleUICardBorder(colorScheme)
        content.textFieldStyle(.plain).font(.system(size: 14 * fontScale))
            .padding(.horizontal, 12).padding(.vertical, 9)
            .background(colorScheme == .dark ? Color.white.opacity(0.05) : Color("NolaSurfaceRaised"), in: shape)
            .overlay(shape.strokeBorder(border, lineWidth: isFocused ? 1.25 : 1))
    }
}

private struct AppleUINumericInput: ViewModifier {
    let enabled: Bool
    @ViewBuilder func body(content: Content) -> some View {
        #if os(iOS)
        content.keyboardType(enabled ? .decimalPad : .default)
        #else
        content
        #endif
    }
}

final class AppleUINumberFormatter: Formatter {
    override func string(for obj: Any?) -> String? { obj as? String }
    override func getObjectValue(_ obj: AutoreleasingUnsafeMutablePointer<AnyObject?>?, for string: String,
                                 errorDescription error: AutoreleasingUnsafeMutablePointer<NSString?>?) -> Bool {
        let trimmed = string.trimmingCharacters(in: .whitespacesAndNewlines)
        let scanner = Scanner(string: trimmed); scanner.locale = Locale.current
        guard trimmed.isEmpty || (scanner.scanDecimal() != nil && scanner.isAtEnd) else {
            error?.pointee = String(localized: "Enter a number") as NSString; return false
        }
        obj?.pointee = string as NSString; return true
    }
    override func isPartialStringValid(_ partialString: String, newEditingString: AutoreleasingUnsafeMutablePointer<NSString?>?,
                                       errorDescription: AutoreleasingUnsafeMutablePointer<NSString?>?) -> Bool { true }
}

// MARK: - Inline Markdown, Wave Reveal & Error Boundary

private struct AppleUIWaveRevealModifier: ViewModifier {
    let active: Bool; let staggerIndex: Int
    @State private var revealed: Bool
    init(active: Bool, staggerIndex: Int) { self.active = active; self.staggerIndex = staggerIndex; _revealed = State(initialValue: !active) }
    func body(content: Content) -> some View {
        content.opacity(revealed ? 1.0 : 0.08).offset(y: revealed ? 0 : 5)
            .onAppear {
                guard !revealed else { return }
                withAnimation(.easeOut(duration: AppleStreamingRevealTiming.duration).delay(Double(min(max(staggerIndex, 0), 8)) * 0.025)) { revealed = true }
            }
            .onChange(of: active) { _, isActive in
                if !isActive && !revealed { withAnimation(.easeOut(duration: AppleStreamingRevealTiming.completionDuration)) { revealed = true } }
            }
    }
}

private final class AppleUIMarkdownCacheEntry: NSObject { let attributed: AttributedString; init(_ attributed: AttributedString) { self.attributed = attributed } }

private enum AppleUIMarkdownCache {
    private static let storage: NSCache<NSString, AppleUIMarkdownCacheEntry> = {
        let cache = NSCache<NSString, AppleUIMarkdownCacheEntry>()
        cache.countLimit = 512; cache.totalCostLimit = 2 * 1024 * 1024; return cache
    }()
    static func attributed(_ raw: String) -> AttributedString {
        guard !raw.isEmpty else { return AttributedString() }
        let key = raw as NSString
        if let hit = storage.object(forKey: key) { return hit.attributed }
        let parsed = AttributedString(inlineMarkdown: raw) ?? AttributedString(raw)
        storage.setObject(AppleUIMarkdownCacheEntry(parsed), forKey: key, cost: max(64, raw.utf8.count))
        return parsed
    }
}

private func appleUIMarkdownAttributed(_ raw: String) -> AttributedString { AppleUIMarkdownCache.attributed(raw) }
private func appleUIButtonText(_ raw: String) -> Text {
    var label = appleUIMarkdownAttributed(raw)
    // Links inside a button cannot be tapped independently. Keep their text
    // and emphasis without a second action or a tint matching the background.
    label.link = nil
    return Text(label)
}

private func appleUIMarkdownText(_ raw: String) -> Text { raw.isEmpty ? Text(raw) : Text(appleUIMarkdownAttributed(raw)) }

private func appleUISlice(_ value: AttributedString, range: Range<Int>) -> Text {
    let lower = value.characters.index(value.startIndex, offsetBy: range.lowerBound)
    let upper = value.characters.index(value.startIndex, offsetBy: range.upperBound)
    return Text(AttributedString(value[lower..<upper]))
}

private func appleUIMarkdownText(_ attributed: AttributedString, reveals: [AppleInlineAppendRevealState.Segment]) -> Text {
    let totalCount = attributed.characters.count
    guard !reveals.isEmpty, totalCount > 0 else { return Text(attributed) }
    var output = Text(verbatim: ""), cursor = 0
    for reveal in reveals where reveal.range.overlaps(0..<totalCount) {
        let lower = max(cursor, reveal.range.lowerBound), upper = min(totalCount, reveal.range.upperBound)
        if cursor < lower { output = output + appleUISlice(attributed, range: cursor..<lower) }
        if lower < upper { output = output + appleUISlice(attributed, range: lower..<upper).customAttribute(ApplePhraseRevealAttribute(id: reveal.id)) }
        cursor = max(cursor, upper)
    }
    if cursor < totalCount { output = output + appleUISlice(attributed, range: cursor..<totalCount) }
    return output
}

private struct AppleUIInlineErrorCaption: View {
    let message: String
    @Environment(\.colorScheme) private var colorScheme
    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "exclamationmark.circle.fill").font(.caption).foregroundStyle(Color("NolaDanger"))
            Text(message).font(.caption).foregroundStyle(Color("NolaDanger")).fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 10).padding(.vertical, 6)
        .background(Color("NolaDanger").opacity(colorScheme == .dark ? 0.16 : 0.09), in: shape)
        .overlay(shape.strokeBorder(Color("NolaDanger").opacity(colorScheme == .dark ? 0.34 : 0.22), lineWidth: 1))
    }
}

// MARK: - Tone, Palette & Raised Card Helpers

private struct AppleUISemanticToneColors { let solid, gradientEnd, foreground, background, border: Color }
private func appleUICardBorder(_ colorScheme: ColorScheme) -> Color { colorScheme == .dark ? Color.white.opacity(0.085) : Color.black.opacity(0.075) }
private func appleUICardShadow(_ colorScheme: ColorScheme) -> Color { colorScheme == .dark ? .clear : Color.black.opacity(0.035) }

private extension View {
    func appleUIRaisedCard(colorScheme: ColorScheme, clipped: Bool = false) -> some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        return Group { if clipped { self.clipShape(shape) } else { self } }
            .background(shape.fill(Color("NolaSurfaceRaised"))
                .shadow(color: appleUICardShadow(colorScheme), radius: colorScheme == .dark ? 0 : 3, x: 0, y: colorScheme == .dark ? 0 : 1))
            .overlay(shape.strokeBorder(appleUICardBorder(colorScheme), lineWidth: 1))
    }
}

private func appleUIChartPalette(for colorScheme: ColorScheme) -> [Color] {
    colorScheme == .dark
        ? [Color(red: 0.486, green: 0.608, blue: 1.000), Color(red: 0.361, green: 0.796, blue: 0.722),
           Color(red: 0.929, green: 0.702, blue: 0.380), Color(red: 0.698, green: 0.588, blue: 1.000),
           Color(red: 0.933, green: 0.549, blue: 0.565), Color(red: 0.580, green: 0.639, blue: 0.722)]
        : [Color(red: 0.310, green: 0.420, blue: 0.929), Color(red: 0.165, green: 0.616, blue: 0.561),
           Color(red: 0.851, green: 0.541, blue: 0.169), Color(red: 0.545, green: 0.424, blue: 0.878),
           Color(red: 0.831, green: 0.400, blue: 0.416), Color(red: 0.392, green: 0.455, blue: 0.545)]
}

private func appleUISemanticToneColors(tone: String, colorScheme: ColorScheme) -> AppleUISemanticToneColors {
    let dark = colorScheme == .dark, palette = appleUIChartPalette(for: colorScheme)
    switch tone.lowercased() {
    case "accent", "info":
        let s = palette[0]
        return .init(solid: s, gradientEnd: dark ? Color(red: 0.612, green: 0.710, blue: 1.000) : Color(red: 0.412, green: 0.518, blue: 0.961),
                     foreground: dark ? Color(red: 0.608, green: 0.706, blue: 1.000) : Color(red: 0.224, green: 0.325, blue: 0.820),
                     background: s.opacity(dark ? 0.13 : 0.08), border: s.opacity(dark ? 0.28 : 0.24))
    case "success":
        let s = palette[1]
        return .init(solid: s, gradientEnd: dark ? Color(red: 0.482, green: 0.855, blue: 0.792) : Color(red: 0.231, green: 0.710, blue: 0.651),
                     foreground: dark ? Color(red: 0.451, green: 0.851, blue: 0.784) : Color(red: 0.114, green: 0.478, blue: 0.431),
                     background: s.opacity(dark ? 0.13 : 0.08), border: s.opacity(dark ? 0.28 : 0.25))
    case "warning":
        let s = palette[2]
        return .init(solid: s, gradientEnd: dark ? Color(red: 0.961, green: 0.780, blue: 0.518) : Color(red: 0.902, green: 0.635, blue: 0.278),
                     foreground: dark ? Color(red: 0.957, green: 0.757, blue: 0.471) : Color(red: 0.639, green: 0.384, blue: 0.078),
                     background: s.opacity(dark ? 0.14 : 0.09), border: s.opacity(dark ? 0.30 : 0.26))
    case "danger", "error", "destructive":
        let s = palette[4]
        return .init(solid: s, gradientEnd: dark ? Color(red: 0.961, green: 0.651, blue: 0.663) : Color(red: 0.878, green: 0.494, blue: 0.510),
                     foreground: dark ? Color(red: 0.957, green: 0.627, blue: 0.643) : Color(red: 0.702, green: 0.259, blue: 0.278),
                     background: s.opacity(dark ? 0.13 : 0.08), border: s.opacity(dark ? 0.28 : 0.24))
    default:
        return .init(solid: palette[5], gradientEnd: dark ? Color(red: 0.667, green: 0.722, blue: 0.792) : Color(red: 0.482, green: 0.545, blue: 0.631),
                     foreground: dark ? Color.white.opacity(0.80) : Color(red: 0.278, green: 0.333, blue: 0.412),
                     background: dark ? Color.white.opacity(0.08) : Color.black.opacity(0.045),
                     border: dark ? Color.white.opacity(0.16) : Color.black.opacity(0.12))
    }
}

private func appleUIParseColor(_ spec: String?, fallbackIndex: Int, colorScheme: ColorScheme) -> Color {
    let palette = appleUIChartPalette(for: colorScheme)
    if let raw = spec?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty {
        switch raw.lowercased() {
        case "accent", "info", "blue", "indigo": return palette[0]
        case "success", "green", "teal": return palette[1]
        case "warning", "amber", "orange": return palette[2]
        case "purple", "plum", "lavender": return palette[3]
        case "danger", "error", "red", "rose": return palette[4]
        case "neutral", "gray", "grey", "slate": return palette[5]
        default:
            if raw.hasPrefix("#"), let rgb = UInt64(raw.dropFirst(), radix: 16) {
                switch raw.count - 1 {
                case 3: return Color(red: Double((rgb & 0xF00) >> 8) / 15, green: Double((rgb & 0x0F0) >> 4) / 15, blue: Double(rgb & 0x00F) / 15)
                case 6: return Color(red: Double((rgb & 0xFF0000) >> 16) / 255, green: Double((rgb & 0x00FF00) >> 8) / 255, blue: Double(rgb & 0x0000FF) / 255)
                case 8: return Color(red: Double((rgb & 0xFF000000) >> 24) / 255, green: Double((rgb & 0x00FF0000) >> 16) / 255, blue: Double((rgb & 0x0000FF00) >> 8) / 255, opacity: Double(rgb & 0x000000FF) / 255)
                default: break
                }
            }
        }
    }
    return palette[abs(fallbackIndex) % palette.count]
}

private func appleUIFormatMetricNumber(_ value: Double, unit: String?) -> String {
    let base: String
    if value.isFinite {
        let f = NumberFormatter(); f.numberStyle = .decimal
        if value.truncatingRemainder(dividingBy: 1) == 0, abs(value) <= Double(Int64.max / 2) {
            f.maximumFractionDigits = 0; base = f.string(from: NSNumber(value: Int64(value))) ?? String(Int64(value))
        } else {
            f.maximumFractionDigits = 2; base = f.string(from: NSNumber(value: value)) ?? String(format: "%.2f", value)
        }
    } else { base = "0" }
    guard let unit, !unit.isEmpty else { return base }
    return (unit == "%" || unit == "°") ? "\(base)\(unit)" : "\(base) \(unit)"
}

// MARK: - 1. Table Primitive

private struct AppleUITableColumn: Identifiable, Hashable {
    var id: String { key }; let key, label, align: String; let sortable: Bool
    var textAlignment: Alignment {
        switch align.lowercased() { case "right", "trailing": .trailing; case "center": .center; default: .leading }
    }
}
private struct AppleUITableCell: Hashable { let text: String; let numericValue: Double? }
private struct AppleUITableRow: Identifiable, Hashable { let id: Int; let cells: [String: AppleUITableCell] }

private struct AppleUITableView: View {
    let columns: [AppleUITableColumn]; let rows: [AppleUITableRow]
    let sortable, searchable, compact: Bool; let caption: String?
    var isStreaming = false; var fontScale: CGFloat = 1
    @State private var sortColumnKey: String?; @State private var sortAscending = true
    @State private var searchQuery = ""; @State private var containerWidth: CGFloat = 0
    @Environment(\.colorScheme) private var colorScheme
    private var filteredAndSortedRows: [AppleUITableRow] {
        let q = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        let filtered = q.isEmpty ? rows : rows.filter { row in columns.contains { (row.cells[$0.key]?.text ?? "").localizedCaseInsensitiveContains(q) } }
        guard let sortKey = sortColumnKey, columns.contains(where: { $0.key == sortKey && sortable && $0.sortable }) else { return filtered }
        return filtered.sorted { lhs, rhs in
            let l = lhs.cells[sortKey], r = rhs.cells[sortKey]
            let cmp: ComparisonResult = if let ln = l?.numericValue, let rn = r?.numericValue {
                ln < rn ? .orderedAscending : (ln > rn ? .orderedDescending : .orderedSame)
            } else { (l?.text ?? "").localizedStandardCompare(r?.text ?? "") }
            return cmp == .orderedSame ? lhs.id < rhs.id : (sortAscending ? cmp == .orderedAscending : cmp == .orderedDescending)
        }
    }
    private func columnWidth(for column: AppleUITableColumn) -> CGFloat {
        let sampleMax = rows.prefix(40).reduce(0) { max($0, $1.cells[column.key]?.text.count ?? 0) }
        return min(max(CGFloat(max(column.label.count + 3, min(sampleMax, 34))) * (compact ? 7.2 : 8.0) + 28, 88), 240)
    }
    private func resolvedColumnWidths() -> [String: CGFloat] {
        let naturals = columns.map { ($0.key, columnWidth(for: $0)) }
        let total = naturals.reduce(CGFloat(0)) { $0 + $1.1 }
        guard containerWidth > 0, total > 0, total < containerWidth else { return Dictionary(naturals, uniquingKeysWith: { first, _ in first }) }
        let scale = containerWidth / total
        return Dictionary(naturals.map { ($0.0, $0.1 * scale) }, uniquingKeysWith: { first, _ in first })
    }
    var body: some View {
        let displayed = filteredAndSortedRows, columnWidths = resolvedColumnWidths()
        let vPad: CGFloat = compact ? 7 : 10, hPad: CGFloat = compact ? 10 : 12
        let primaryFg = colorScheme == .dark ? Color.white : Color.primary
        let secondaryFg = colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary
        let headerFill = colorScheme == .dark ? Color.white.opacity(0.045) : Color.black.opacity(0.03)
        let stripeFill = colorScheme == .dark ? Color.white.opacity(0.022) : Color.black.opacity(0.018)
        let hairline = appleUICardBorder(colorScheme)
        let accentColor = appleUISemanticToneColors(tone: "accent", colorScheme: colorScheme).solid
        let hasCaption = caption?.isEmpty == false
        VStack(alignment: .leading, spacing: 8) {
            if hasCaption || searchable {
                HStack(alignment: .center, spacing: 10) {
                    if let caption, !caption.isEmpty { Text(caption).font(.caption.weight(.medium)).foregroundStyle(secondaryFg).lineLimit(2) }
                    if hasCaption && searchable { Spacer(minLength: 8) }
                    if searchable {
                        HStack(spacing: 6) {
                            Image(systemName: "magnifyingglass").font(.caption2.weight(.medium)).foregroundStyle(secondaryFg)
                            TextField(String(localized: "a2ui.table.search", defaultValue: "Filter rows…"), text: $searchQuery).textFieldStyle(.plain).font(.caption)
                            if !searchQuery.isEmpty {
                                Button { searchQuery = "" } label: { Image(systemName: "xmark.circle.fill").font(.caption2).foregroundStyle(secondaryFg) }
                                    .buttonStyle(.plain).accessibilityLabel(String(localized: "common.clear", defaultValue: "Clear"))
                            }
                        }
                        .padding(.horizontal, 9).padding(.vertical, 5).frame(maxWidth: hasCaption ? 190 : .infinity)
                        .background(Color("NolaSurfaceRaised"), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(hairline, lineWidth: 1))
                    }
                }
            }
            ScrollView(.horizontal, showsIndicators: true) {
                VStack(alignment: .leading, spacing: 0) {
                    HStack(spacing: 0) {
                        ForEach(columns) { col in
                            let isSorted = sortColumnKey == col.key, width = columnWidths[col.key] ?? columnWidth(for: col)
                            if sortable && col.sortable {
                                Button {
                                    if sortColumnKey == col.key { sortAscending.toggle() } else { sortColumnKey = col.key; sortAscending = true }
                                } label: {
                                    HStack(spacing: 4) {
                                        if col.textAlignment == .trailing { Spacer(minLength: 0) }
                                        Text(col.label).font(.system(size: 12.5 * fontScale, weight: .semibold)).foregroundStyle(primaryFg).lineLimit(1)
                                        Image(systemName: isSorted ? (sortAscending ? "chevron.up" : "chevron.down") : "chevron.up.chevron.down")
                                            .font(.caption2.weight(.semibold)).foregroundStyle(isSorted ? accentColor : secondaryFg.opacity(0.6))
                                        if col.textAlignment == .leading { Spacer(minLength: 0) }
                                    }.padding(.horizontal, hPad).padding(.vertical, vPad).frame(width: width, alignment: col.textAlignment).contentShape(Rectangle())
                                }.buttonStyle(.plain)
                            } else {
                                Text(col.label).font(.system(size: 12.5 * fontScale, weight: .semibold)).foregroundStyle(primaryFg).lineLimit(1)
                                    .padding(.horizontal, hPad).padding(.vertical, vPad).frame(width: width, alignment: col.textAlignment)
                            }
                        }
                    }.background(headerFill)
                    Rectangle().fill(hairline).frame(height: 1)
                    if displayed.isEmpty {
                        Text(String(localized: "a2ui.table.empty", defaultValue: "No matching rows")).font(.caption).foregroundStyle(secondaryFg)
                            .padding(.horizontal, hPad).padding(.vertical, 14).frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        ForEach(Array(displayed.enumerated()), id: \.element.id) { rowOffset, row in
                            let rowContent = HStack(spacing: 0) {
                                ForEach(columns) { col in
                                    Text(row.cells[col.key]?.text ?? "").font(.system(size: 13.5 * fontScale)).monospacedDigit().lineSpacing(3)
                                        .foregroundStyle(primaryFg).lineLimit(compact ? 2 : 3).textSelection(.enabled)
                                        .padding(.horizontal, hPad).padding(.vertical, vPad)
                                        .frame(width: columnWidths[col.key] ?? columnWidth(for: col), alignment: col.textAlignment)
                                }
                            }.background(rowOffset.isMultiple(of: 2) ? Color.clear : stripeFill)
                            if isStreaming { rowContent.modifier(AppleUIWaveRevealModifier(active: true, staggerIndex: rowOffset)) } else { rowContent }
                            if rowOffset < displayed.count - 1 { Rectangle().fill(hairline.opacity(0.7)).frame(height: 0.75) }
                        }
                    }
                }
            }
            .appleUIRaisedCard(colorScheme: colorScheme, clipped: true)
            .background(GeometryReader { proxy in
                Color.clear.onAppear { containerWidth = proxy.size.width }
                    .onChange(of: proxy.size.width) { _, w in if abs(containerWidth - w) > 0.5 { containerWidth = w } }
            })
        }
    }
}

// MARK: - 2. Chart Primitive

private struct AppleUIChartDatum: Identifiable, Hashable { let id: Int; let label: String; let value: Double; let colorSpec: String? }

private struct AppleUIPieSliceShape: Shape {
    let startAngle, endAngle: Angle
    func path(in rect: CGRect) -> Path {
        let center = CGPoint(x: rect.midX, y: rect.midY)
        var path = Path(); path.move(to: center)
        path.addArc(center: center, radius: min(rect.width, rect.height) / 2, startAngle: startAngle, endAngle: endAngle, clockwise: false)
        path.closeSubpath(); return path
    }
}

private struct AppleUIChartView: View {
    let chartType: String; let title: String?; let series: [AppleUIChartDatum]; let unit: String?; let showLegend: Bool
    @Environment(\.colorScheme) private var colorScheme
    private var normalizedType: String { ["line", "pie", "donut", "bar"].contains(chartType.lowercased()) ? chartType.lowercased() : "bar" }
    var body: some View {
        let primaryFg = colorScheme == .dark ? Color.white : Color.primary
        let secondaryFg = colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary
        VStack(alignment: .leading, spacing: 12) {
            if let title, !title.isEmpty { Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(primaryFg) }
            switch normalizedType {
            case "line": lineChart(secondaryFg: secondaryFg)
            case "pie": pieChart(isDonut: false, primaryFg: primaryFg, secondaryFg: secondaryFg)
            case "donut": pieChart(isDonut: true, primaryFg: primaryFg, secondaryFg: secondaryFg)
            default: barChart(secondaryFg: secondaryFg)
            }
            if showLegend { legendView(primaryFg: primaryFg, secondaryFg: secondaryFg) }
        }
        .padding(14).frame(maxWidth: .infinity, alignment: .leading).appleUIRaisedCard(colorScheme: colorScheme)
    }
    private func dashedGridlines(count: Int, color: Color) -> some View {
        GeometryReader { geo in
            Path { path in
                guard count >= 2 else { return }
                for i in 0..<count {
                    let y = geo.size.height * CGFloat(i) / CGFloat(count - 1)
                    path.move(to: CGPoint(x: 0, y: y)); path.addLine(to: CGPoint(x: geo.size.width, y: y))
                }
            }.stroke(color, style: StrokeStyle(lineWidth: 0.75, dash: [3, 3]))
        }
    }
    private func barChart(secondaryFg: Color) -> some View {
        let maxValue = max(series.map { max($0.value, 0) }.max() ?? 0, 1e-9)
        let gridColor = colorScheme == .dark ? Color.white.opacity(0.10) : Color.black.opacity(0.085)
        return GeometryReader { geo in
            let barPlotHeight = max(geo.size.height - 42, 40)
            ZStack(alignment: .bottom) {
                dashedGridlines(count: 3, color: gridColor).frame(height: barPlotHeight).padding(.bottom, 22)
                HStack(alignment: .bottom, spacing: 10) {
                    ForEach(series) { datum in
                        let barHeight = max(CGFloat(max(datum.value, 0) / maxValue) * barPlotHeight, datum.value > 0 ? 4 : 0)
                        // Bars are one series. Only slices need colours to tell them apart.
                        let barColor = appleUIParseColor(datum.colorSpec, fallbackIndex: 0, colorScheme: colorScheme)
                        VStack(spacing: 4) {
                            Text(appleUIFormatMetricNumber(datum.value, unit: unit)).font(.caption2.monospacedDigit()).foregroundStyle(secondaryFg)
                                .lineLimit(1).minimumScaleFactor(0.75).padding(.horizontal, 2).background(Color("NolaSurfaceRaised").opacity(0.88)).frame(height: 16)
                            UnevenRoundedRectangle(topLeadingRadius: 6, bottomLeadingRadius: 2, bottomTrailingRadius: 2, topTrailingRadius: 6, style: .continuous)
                                .fill(LinearGradient(colors: [barColor, barColor.opacity(0.78)], startPoint: .top, endPoint: .bottom)).frame(height: barHeight)
                            Text(datum.label).font(.caption2).foregroundStyle(secondaryFg).lineLimit(1).truncationMode(.tail).frame(height: 18)
                        }.frame(maxWidth: .infinity)
                    }
                }
            }
        }.frame(height: 182)
    }
    private func smoothLinePath(points: [CGPoint]) -> Path {
        var path = Path()
        guard let first = points.first else { return path }
        path.move(to: first)
        for i in 1..<points.count {
            let p = points[i - 1], c = points[i], midX = (p.x + c.x) / 2
            path.addCurve(to: c, control1: CGPoint(x: midX, y: p.y), control2: CGPoint(x: midX, y: c.y))
        }
        return path
    }
    private func lineChart(secondaryFg: Color) -> some View {
        let values = series.map(\.value), minVal = min(values.min() ?? 0, 0), span = max(max(values.max() ?? 1, minVal + 1e-9) - minVal, 1e-9)
        let strokeColor = appleUIParseColor(series.first?.colorSpec, fallbackIndex: 0, colorScheme: colorScheme)
        let gridColor = colorScheme == .dark ? Color.white.opacity(0.10) : Color.black.opacity(0.085)
        return VStack(alignment: .leading, spacing: 6) {
            GeometryReader { geo in
                let w = max(geo.size.width, 1), h = max(geo.size.height, 1), inset: CGFloat = 10
                let usableW = max(w - inset * 2, 1), usableH = max(h - inset * 2, 1)
                let points: [CGPoint] = series.enumerated().map { idx, datum in
                    let x = series.count <= 1 ? w / 2 : inset + usableW * CGFloat(idx) / CGFloat(series.count - 1)
                    return CGPoint(x: x, y: inset + usableH * (1 - CGFloat((datum.value - minVal) / span)))
                }
                ZStack {
                    dashedGridlines(count: 3, color: gridColor).padding(.vertical, inset)
                    if points.count >= 2 {
                        let curve = smoothLinePath(points: points)
                        Path { area in
                            area.addPath(curve)
                            if let last = points.last, let first = points.first {
                                area.addLine(to: CGPoint(x: last.x, y: h - inset)); area.addLine(to: CGPoint(x: first.x, y: h - inset)); area.closeSubpath()
                            }
                        }.fill(LinearGradient(colors: [strokeColor.opacity(0.16), .clear], startPoint: .top, endPoint: .bottom))
                        curve.stroke(strokeColor, style: StrokeStyle(lineWidth: 2.25, lineCap: .round, lineJoin: .round))
                    }
                    ForEach(Array(points.enumerated()), id: \.offset) { idx, pt in
                        let dotColor = appleUIParseColor(series[idx].colorSpec, fallbackIndex: 0, colorScheme: colorScheme)
                        Circle().fill(Color("NolaSurfaceRaised")).frame(width: 8, height: 8).overlay(Circle().strokeBorder(dotColor, lineWidth: 2)).position(pt)
                    }
                }
            }.frame(height: 156)
            HStack {
                ForEach(Array(series.enumerated()), id: \.element.id) { idx, datum in
                    if series.count <= 6 || idx == 0 || idx == series.count - 1 || idx == series.count / 2 {
                        Text(datum.label).font(.caption2).foregroundStyle(secondaryFg).lineLimit(1)
                        if idx < series.count - 1 { Spacer(minLength: 4) }
                    }
                }
            }
        }
    }
    @ViewBuilder private func pieChart(isDonut: Bool, primaryFg: Color, secondaryFg: Color) -> some View {
        let positiveItems = series.enumerated().filter { $0.element.value > 0 }
        let total = positiveItems.reduce(0.0) { $0 + $1.element.value }
        if total <= 0 {
            AppleUIInlineErrorCaption(message: String(localized: "a2ui.chart.noPositiveValues", defaultValue: "Chart has no positive values to display."))
        } else {
            let slices: [(index: Int, start: Angle, end: Angle, color: Color)] = {
                var running = -90.0
                return positiveItems.map { pair in
                    let start = Angle.degrees(running); running += (pair.element.value / total) * 360.0
                    return (pair.offset, start, Angle.degrees(running), appleUIParseColor(pair.element.colorSpec, fallbackIndex: pair.offset, colorScheme: colorScheme))
                }
            }()
            HStack {
                Spacer(minLength: 0)
                ZStack {
                    ForEach(slices, id: \.index) { slice in
                        AppleUIPieSliceShape(startAngle: slice.start, endAngle: slice.end).fill(slice.color)
                            .overlay(AppleUIPieSliceShape(startAngle: slice.start, endAngle: slice.end).stroke(Color("NolaSurfaceRaised"), lineWidth: 2))
                    }
                    if isDonut {
                        Circle().fill(Color("NolaSurfaceRaised")).frame(width: 94, height: 94)
                        VStack(spacing: 2) {
                            Text(appleUIFormatMetricNumber(total, unit: unit)).font(.headline.weight(.semibold).monospacedDigit())
                                .tracking(-0.3).foregroundStyle(primaryFg).lineLimit(1).minimumScaleFactor(0.65)
                            Text(String(localized: "a2ui.chart.total", defaultValue: "Total")).font(.caption2.weight(.medium)).foregroundStyle(secondaryFg)
                        }.frame(width: 82)
                    }
                }.frame(width: 158, height: 158)
                Spacer(minLength: 0)
            }
        }
    }
    private func legendView(primaryFg: Color, secondaryFg: Color) -> some View {
        let total = series.reduce(0.0) { $0 + max($1.value, 0) }, isCircular = normalizedType == "pie" || normalizedType == "donut"
        return LazyVGrid(columns: [GridItem(.adaptive(minimum: 148), spacing: 14, alignment: .leading)], alignment: .leading, spacing: 7) {
            ForEach(Array(series.enumerated()), id: \.element.id) { idx, datum in
                HStack(spacing: 5) {
                    Circle().fill(appleUIParseColor(datum.colorSpec, fallbackIndex: idx, colorScheme: colorScheme)).frame(width: 8, height: 8)
                    Text(datum.label).font(.caption).foregroundStyle(primaryFg).lineLimit(1)
                    Spacer(minLength: 2)
                    let formatted = appleUIFormatMetricNumber(datum.value, unit: unit)
                    Text(isCircular && total > 0 && datum.value >= 0 ? "\(formatted) (\(Int(((datum.value / total) * 100).rounded()))%)" : formatted)
                        .font(.caption2.monospacedDigit()).foregroundStyle(secondaryFg).lineLimit(1)
                }
            }
        }
    }
}

// MARK: - 3-7. Metric, Badge, Progress, Accordion & Callout Primitives

private struct AppleUIMetricView: View {
    let label, value: String; let delta: String?; let trend: String; let caption: String?
    @Environment(\.colorScheme) private var colorScheme
    var body: some View {
        let primaryFg = colorScheme == .dark ? Color.white : Color.primary
        let secondaryFg = colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary
        let trendIcon = trend.lowercased() == "up" ? "arrow.up.right" : (trend.lowercased() == "down" ? "arrow.down.right" : "minus")
        let trendTone = trend.lowercased() == "up" ? "success" : (trend.lowercased() == "down" ? "danger" : "neutral")
        let trendColors = appleUISemanticToneColors(tone: trendTone, colorScheme: colorScheme)
        VStack(alignment: .leading, spacing: 6) {
            if !label.isEmpty { Text(label).font(.caption.weight(.medium)).foregroundStyle(secondaryFg) }
            Text(value).font(.title2.weight(.semibold).monospacedDigit()).tracking(-0.4).foregroundStyle(primaryFg)
                .lineLimit(1).minimumScaleFactor(0.7).textSelection(.enabled)
            // The change has a line of its own, so it also fits when two stand side by side on a phone.
            if delta?.isEmpty == false || caption?.isEmpty == false {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if let delta, !delta.isEmpty {
                        HStack(spacing: 3) {
                            Image(systemName: trendIcon).font(.caption2.weight(.bold))
                            Text(delta).font(.caption.weight(.semibold).monospacedDigit())
                        }
                        .fixedSize()
                        .foregroundStyle(trendColors.foreground).padding(.horizontal, 8).padding(.vertical, 3)
                        .background(trendColors.background, in: Capsule()).overlay(Capsule().strokeBorder(trendColors.border, lineWidth: 0.75))
                    }
                    if let caption, !caption.isEmpty { Text(caption).font(.caption).foregroundStyle(secondaryFg).fixedSize(horizontal: false, vertical: true) }
                }
            }
        }
        .padding(14).frame(maxWidth: .infinity, alignment: .leading).appleUIRaisedCard(colorScheme: colorScheme)
    }
}

private struct AppleUIBadgeView: View {
    let text, tone: String
    @Environment(\.colorScheme) private var colorScheme
    var body: some View {
        let c = appleUISemanticToneColors(tone: tone, colorScheme: colorScheme)
        Text(text).font(.caption.weight(.medium)).foregroundStyle(c.foreground).padding(.horizontal, 9).padding(.vertical, 3)
            .background(c.background, in: Capsule()).overlay(Capsule().strokeBorder(c.border, lineWidth: 0.75))
    }
}

private struct AppleUIProgressView: View {
    let value, maxValue: Double; let label: String?; let showPercent: Bool; let tone: String
    @Environment(\.colorScheme) private var colorScheme
    private var fraction: Double { maxValue > 0 ? min(max(value / maxValue, 0), 1) : 0 }
    var body: some View {
        let c = appleUISemanticToneColors(tone: tone, colorScheme: colorScheme)
        let pct = "\(Int((fraction * 100).rounded()))%"
        VStack(alignment: .leading, spacing: 6) {
            if (label?.isEmpty == false) || showPercent {
                HStack(spacing: 8) {
                    if let label, !label.isEmpty { Text(label).font(.subheadline.weight(.medium)).foregroundStyle(colorScheme == .dark ? Color.white : Color.primary) }
                    Spacer(minLength: 4)
                    if showPercent { Text(pct).font(.caption.weight(.semibold).monospacedDigit()).foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary) }
                }
            }
            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(colorScheme == .dark ? Color.white.opacity(0.09) : Color.black.opacity(0.065))
                    Capsule().fill(LinearGradient(colors: [c.solid, c.gradientEnd], startPoint: .leading, endPoint: .trailing))
                        .frame(width: max(0, geo.size.width * CGFloat(fraction))).animation(.easeInOut(duration: 0.25), value: fraction)
                }
            }
            .frame(height: 7).accessibilityElement(children: .ignore)
            .accessibilityLabel(label ?? String(localized: "a2ui.progress", defaultValue: "Progress")).accessibilityValue(pct)
        }
    }
}

private struct AppleUIAccordionView<Content: View>: View {
    let title: String; let subtitle: String?; let fontScale: CGFloat; let content: () -> Content
    @State private var isExpanded: Bool
    @Environment(\.colorScheme) private var colorScheme
    init(title: String, subtitle: String?, defaultExpanded: Bool, fontScale: CGFloat = 1, @ViewBuilder content: @escaping () -> Content) {
        self.title = title; self.subtitle = subtitle; self.fontScale = fontScale; self.content = content; _isExpanded = State(initialValue: defaultExpanded)
    }
    var body: some View {
        let secondaryFg = colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary, hairline = appleUICardBorder(colorScheme)
        VStack(alignment: .leading, spacing: 0) {
            Button { withAnimation(.easeInOut(duration: 0.18)) { isExpanded.toggle() } } label: {
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(colorScheme == .dark ? Color.white : Color.primary).frame(maxWidth: .infinity, alignment: .leading)
                        if let subtitle, !subtitle.isEmpty {
                            Text(subtitle).font(.system(size: 12.5 * fontScale)).lineSpacing(3.5).foregroundStyle(secondaryFg).frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                    Image(systemName: "chevron.down").font(.caption.weight(.semibold)).foregroundStyle(secondaryFg)
                        .rotationEffect(.degrees(isExpanded ? 180 : 0)).animation(.easeInOut(duration: 0.18), value: isExpanded)
                }.padding(.horizontal, 14).padding(.vertical, 11).contentShape(Rectangle())
            }.buttonStyle(.plain)
            if isExpanded {
                Rectangle().fill(hairline).frame(height: 1)
                content().lineSpacing(3.5).padding(14).frame(maxWidth: .infinity, alignment: .leading)
            }
        }.appleUIRaisedCard(colorScheme: colorScheme, clipped: true)
    }
}

private struct AppleUICalloutView: View {
    let title: String?; let text, tone: String; var fontScale: CGFloat = 1
    @Environment(\.colorScheme) private var colorScheme
    private var iconName: String {
        switch tone.lowercased() {
        case "success": "checkmark.circle.fill"
        case "warning": "exclamationmark.triangle.fill"
        case "danger", "error": "xmark.octagon.fill"
        default: "info.circle.fill"
        }
    }
    var body: some View {
        let c = appleUISemanticToneColors(tone: tone, colorScheme: colorScheme)
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: iconName).font(.subheadline.weight(.semibold)).foregroundStyle(c.solid).padding(.top, 1)
            VStack(alignment: .leading, spacing: 4) {
                if let title, !title.isEmpty {
                    Text(title).font(.system(size: 14 * fontScale, weight: .semibold))
                        .foregroundStyle(colorScheme == .dark ? Color.white : Color.primary).fixedSize(horizontal: false, vertical: true)
                }
                if !text.isEmpty {
                    appleUIMarkdownText(text).font(.system(size: 13.5 * fontScale)).lineSpacing(4)
                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.88) : Color.primary.opacity(0.88))
                        .tint(c.solid).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, 16).padding(.trailing, 14).padding(.vertical, 12)
        .background(c.background, in: shape)
        .overlay(alignment: .leading) { Capsule().fill(c.solid).frame(width: 3).padding(.vertical, 10).padding(.leading, 4) }
        .overlay(shape.strokeBorder(c.border, lineWidth: 1))
    }
}

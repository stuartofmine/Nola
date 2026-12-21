// SPDX-License-Identifier: Apache-2.0
// Shared iOS/macOS renderer for Core-resolved component instances.
import SwiftUI

/// Host owns draft lifetime and presentation; this view only draws resolved nodes.
/// The node ID, rather than its revision, is the SwiftUI identity so edits do not
/// recreate focused controls during a streamed update.
struct AppleUINodeView<JSON: JournalJSONValue>: View {
    let id: String
    let snapshot: AppleUISnapshot<JSON>
    let value: (String, String, JSON?) -> JSON?
    let edit: (String, String, JSON) -> Void
    let dispatch: (AppleUIActionReference) -> Void
    let present: (String) -> Void
    var depth = 0
    var presentationOnly = false
    var actionsDisabled = false
    var isStreaming = false
    var staggerIndex = 0
    var onTextFocusChanged: (String, Bool) -> Void = { _, _ in }
    @State private var selectedTab = 0
    @State private var numericDraft: String?
    @FocusState private var textFocused: Bool
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.appleStreamingRevealMode) private var streamingRevealMode
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    private var fontScale: CGFloat {
        (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }

    private var isStreamingActive: Bool {
        isStreaming || streamingRevealMode == .appendOnly || streamingRevealMode == .newBlock
    }

    private func isWaveRevealComponent(_ name: String) -> Bool {
        switch name {
        case "Row", "Metric", "Badge", "Callout", "Table", "Chart",
             "Progress", "Accordion", "ChoicePicker", "TextField", "Button", "Divider":
            return true
        default:
            return false
        }
    }

    var body: some View {
        if depth <= 32, let node = snapshot.nodes[id] {
            let content = VStack(alignment: .leading, spacing: 6) {
                component(node)
                let nonEmptyErrors = node.validation_errors.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
                ForEach(Array(nonEmptyErrors.enumerated()), id: \.offset) { _, message in
                    AppleUIInlineErrorCaption(message: message)
                }
            }
            .disabled(snapshot.phase != .ready || scalar(node.props["disabled"], as: Bool.self) == true)

            if !presentationOnly && isStreamingActive && isWaveRevealComponent(node.component) {
                content.modifier(AppleUIWaveRevealModifier(active: true, staggerIndex: staggerIndex))
            } else {
                content
            }
        }
    }

    @ViewBuilder private func component(_ node: AppleUINode<JSON>) -> some View {
        if presentationOnly && ["TextField", "CheckBox", "Slider", "ChoicePicker", "DateTimeInput"].contains(node.component) {
            // A Button label is presentation, not a disabled nested control.
            // Disabled label descendants incorrectly mark the native AXButton disabled.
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
                let secondary = isSecondaryTextVariant(variant)
                let lineSpacing = textLineSpacing(variant)
                if presentationOnly {
                    appleUIMarkdownText(rawText)
                        .font(textFont(variant))
                        .fontWeight(fontWeight)
                        .lineSpacing(lineSpacing)
                        .tint(Color("AccentColor"))
                } else if !isStreamingActive {
                    Text(appleUIMarkdownAttributed(rawText))
                        .font(textFont(variant))
                        .fontWeight(fontWeight)
                        .lineSpacing(lineSpacing)
                        .foregroundStyle(secondary ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary))
                        .tint(Color("AccentColor"))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    let attributed = appleUIMarkdownAttributed(rawText)
                    let rendered = String(attributed.characters)
                    AppleStreamingInlineText(renderedText: rendered, streaming: true) { segments in
                        appleUIMarkdownText(attributed, reveals: segments)
                    }
                    .font(textFont(variant))
                    .fontWeight(fontWeight)
                    .lineSpacing(lineSpacing)
                    .foregroundStyle(secondary ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary))
                    .tint(Color("AccentColor"))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        case "Icon":
            AppleUIIconView(name: node.props["name"]?.journalString,
                svgPath: node.props["name"]?.journalObject?["svgPath"]?.journalString,
                label: node.props["ariaLabel"]?.journalString ?? node.props["name"]?.journalString ?? String(localized: "Icon"))
        case "Row", "Column", "List":
            let isRow = node.component == "Row"
            let childIDs = node.slots["children"] ?? []
            let isStretchableRow = isRow && !childIDs.isEmpty && childIDs.allSatisfy { childID in
                guard let childNode = snapshot.nodes[childID] else { return false }
                return childNode.component == "Metric" || childNode.component == "Card"
            }
            let defaultAlign = isRow ? (isStretchableRow ? "stretch" : "center") : "stretch"
            AppleUIAxisLayout(
                horizontal: isRow || (node.component == "List" && node.props["direction"]?.journalString == "horizontal"),
                justify: node.props["justify"]?.journalString ?? "start",
                align: node.props["align"]?.journalString ?? defaultAlign,
                spacing: layoutGap(node.props["gap"])
            ) {
                children(node, "children", weighted: node.component != "List")
            }
        case "Card":
            let slotName = (node.slots["child"]?.isEmpty == false) ? "child" : "children"
            if depth == 0 {
                let cardShape = RoundedRectangle(cornerRadius: 16, style: .continuous)
                VStack(alignment: .leading, spacing: 12) {
                    children(node, slotName)
                }
                .padding(18)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    cardShape
                        .fill(Color("NolaSurface"))
                        .shadow(
                            color: appleUICardShadow(colorScheme),
                            radius: colorScheme == .dark ? 0 : 6,
                            y: colorScheme == .dark ? 0 : 2
                        )
                )
                .overlay(
                    cardShape
                        .strokeBorder(appleUICardBorder(colorScheme), lineWidth: 1)
                )
            } else {
                VStack(alignment: .leading, spacing: 10) {
                    children(node, slotName)
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color("NolaSurfaceRaised"), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(appleUICardBorder(colorScheme), lineWidth: 1)
                )
            }
        case "Divider":
            Divider()
                .padding(.vertical, 4)
        case "Button":
            if presentationOnly {
                children(node, "child", presentationOnly: true)
            } else {
                let variant = node.props["variant"]?.journalString ?? "default"
                let minButtonHeight = variant == "primary" ? primaryButtonMinHeight : controlHeight
                Button {
                    if let action = node.actions["action"] { dispatch(action) }
                } label: {
                    children(node, "child", presentationOnly: true)
                        .allowsHitTesting(false)
                        .frame(maxWidth: .infinity, minHeight: minButtonHeight)
                }
                .buttonStyle(AppleUIButtonStyle(variant: variant, fontScale: fontScale))
                .padding(.top, variant == "primary" ? 4 : 0)
                .accessibilityIdentifier("a2ui.action.\(node.component_id)")
                .disabled(actionsDisabled || node.actions["action"] == nil || !node.validation_errors.isEmpty)
            }
        case "TextField":
            let labelText = label(node)
            let placeholder = node.props["placeholder"]?.journalString ?? ""
            let isLongText = node.props["variant"]?.journalString == "longText"
            VStack(alignment: .leading, spacing: 8) {
                if !labelText.isEmpty {
                    Text(labelText)
                        .font(fieldLabelFont)
                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.86) : Color.primary)
                        .contentShape(Rectangle())
                        .onTapGesture { textFocused = true }
                }
                if node.props["variant"]?.journalString == "obscured" {
                    SecureField(placeholder, text: binding(node, default: "")).focused($textFocused)
                        .modifier(AppleUITextFieldSurface(isFocused: textFocused, fontScale: fontScale))
                        .accessibilityIdentifier("a2ui.field.\(node.component_id)")
                } else if node.props["variant"]?.journalString == "number" {
                    TextField(placeholder, text: numericBinding(node))
                        .modifier(AppleUINumericInput(enabled: true))
                        .modifier(AppleUITextFieldSurface(isFocused: textFocused, fontScale: fontScale))
                        .focused($textFocused)
                        .accessibilityIdentifier("a2ui.field.\(node.component_id)")
                } else if isLongText {
                    TextField(placeholder, text: binding(node, default: ""), axis: .vertical)
                        .lineLimit(3...6)
                        .modifier(AppleUINumericInput(enabled: false))
                        .modifier(AppleUITextFieldSurface(isFocused: textFocused, fontScale: fontScale))
                        .focused($textFocused)
                        .accessibilityIdentifier("a2ui.field.\(node.component_id)")
                } else {
                    TextField(placeholder, text: binding(node, default: ""), axis: .horizontal)
                        .modifier(AppleUINumericInput(enabled: false))
                        .modifier(AppleUITextFieldSurface(isFocused: textFocused, fontScale: fontScale))
                        .focused($textFocused)
                        .accessibilityIdentifier("a2ui.field.\(node.component_id)")
                }
            }.frame(minHeight: controlHeight)
                .disabled(node.bindings["value"] == nil)
                .onChange(of: textFocused) { _, focused in
                    if !focused { numericDraft = nil }
                    onTextFocusChanged(id, focused)
                }
                .onChange(of: snapshot.revision) { _, _ in
                    if !textFocused { numericDraft = nil }
                }
                .onDisappear { onTextFocusChanged(id, false) }
        case "CheckBox":
            Toggle(isOn: binding(node, default: false)) {
                Text(label(node))
                    .font(textFont(nil))
                    .lineSpacing(3)
            }
            .tint(Color("NolaSuccess"))
            .frame(minHeight: controlHeight).contentShape(Rectangle())
            .disabled(node.bindings["value"] == nil)
        case "Slider":
            let minimum = scalar(node.props["min"], as: Double.self) ?? 0
            let maximum = scalar(node.props["max"], as: Double.self) ?? 100
            if minimum.isFinite, maximum.isFinite, minimum < maximum {
                let steps = scalar(node.props["steps"], as: Double.self) ?? 0
                let rawValue = scalar(value(id, "value", node.props["value"]), as: Double.self) ?? minimum
                let currentValue = rawValue.isFinite ? rawValue : minimum
                let formattedValue: String = {
                    if currentValue.rounded() == currentValue,
                       let exactInt = Int(exactly: currentValue.rounded()) {
                        return String(exactInt)
                    }
                    return String(format: "%.1f", currentValue)
                }()
                let step = (steps.isFinite && steps > 0) ? (maximum - minimum) / steps : 0
                let sliderLabel = label(node)
                VStack(alignment: .leading, spacing: 8) {
                    if !sliderLabel.isEmpty {
                        HStack {
                            Text(sliderLabel)
                                .font(fieldLabelFont)
                            Spacer()
                            Text(formattedValue)
                                .font(.subheadline.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                    }
                    if step.isFinite, step > 0 {
                        Slider(value: binding(node, default: minimum), in: minimum...maximum, step: step)
                            .tint(appleUISemanticToneColors(tone: "accent", colorScheme: colorScheme).solid)
                    } else {
                        Slider(value: binding(node, default: minimum), in: minimum...maximum)
                            .tint(appleUISemanticToneColors(tone: "accent", colorScheme: colorScheme).solid)
                    }
                }.accessibilityLabel(sliderLabel).frame(minHeight: controlHeight)
                    .disabled(node.bindings["value"] == nil)
            }
        case "ChoicePicker":
            let labelText = label(node)
            let rawCurrent = value(id, "value", node.props["value"])
            let isMultiple = node.props["variant"]?.journalString == "multipleSelection"
            let selectedValues: [JSON] = {
                if let arr = rawCurrent?.journalArray {
                    return arr
                }
                if let current = rawCurrent, !current.journalIsNull {
                    return [current]
                }
                return []
            }()
            let expectsArray = isMultiple
                || node.props["value"]?.journalArray != nil
                || rawCurrent?.journalArray != nil
            VStack(alignment: .leading, spacing: 8) {
                if !labelText.isEmpty {
                    Text(labelText)
                        .font(fieldLabelFont)
                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.86) : Color.primary)
                }
                AppleUIFlowLayout(spacing: 8, lineSpacing: 8) {
                    ForEach(Array((node.props["options"]?.journalArray ?? []).enumerated()), id: \.offset) { _, option in
                        if let fields = option.journalObject, let optionValue = fields["value"] {
                            let isSelected = selectedValues.contains(optionValue)
                            let optionLabel = fields["label"]?.journalString ?? displayString(optionValue)
                            Button {
                                if isMultiple {
                                    var next = selectedValues
                                    if let index = next.firstIndex(of: optionValue) {
                                        next.remove(at: index)
                                    } else {
                                        next.append(optionValue)
                                    }
                                    if let encoded = encode(next) { edit(id, "value", encoded) }
                                } else if expectsArray {
                                    if let encoded = encode([optionValue]) { edit(id, "value", encoded) }
                                } else {
                                    edit(id, "value", optionValue)
                                }
                            } label: {
                                HStack(spacing: 5) {
                                    if isSelected {
                                        Image(systemName: "checkmark")
                                            .font(.caption2.weight(.bold))
                                    }
                                    Text(optionLabel)
                                        .font(.system(size: 13 * fontScale, weight: isSelected ? .semibold : .medium))
                                        .lineLimit(1)
                                }
                            }
                            .buttonStyle(AppleUIChoiceOptionButtonStyle(isSelected: isSelected))
                            .accessibilityAddTraits(isSelected ? .isSelected : [])
                            .disabled(node.bindings["value"] == nil)
                        }
                    }
                }
            }
        case "DateTimeInput":
            AppleUIDateInput(label: label(node),
                rawValue: value(id, "value", node.props["value"])?.journalString ?? "",
                enableDate: scalar(node.props["enableDate"], as: Bool.self) ?? false,
                enableTime: scalar(node.props["enableTime"], as: Bool.self) ?? false,
                minimum: node.props["min"]?.journalString, maximum: node.props["max"]?.journalString,
                changed: { newValue in if let encoded = encode(newValue) { edit(id, "value", encoded) } })
                .frame(minHeight: controlHeight).disabled(node.bindings["value"] == nil)
        case "Tabs":
            let titles = node.props["tab_titles"]?.journalArray?.compactMap(\.journalString) ?? []
            let pickerLabel = label(node).isEmpty ? String(localized: "a2ui.tabs", defaultValue: "Tabs") : label(node)
            let maxTabIndex = max(1, titles.count) - 1
            let clampedTab = min(max(selectedTab, 0), maxTabIndex)
            let tabSelection = Binding<Int>(
                get: { min(max(selectedTab, 0), maxTabIndex) },
                set: { selectedTab = min(max($0, 0), maxTabIndex) }
            )
            VStack(alignment: .leading, spacing: 12) {
                if !titles.isEmpty {
                    if titles.count <= 5 {
                        Picker(pickerLabel, selection: tabSelection) {
                            ForEach(Array(titles.enumerated()), id: \.offset) { index, title in Text(title).tag(index) }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .accessibilityLabel(pickerLabel)
                    } else {
                        Picker(pickerLabel, selection: tabSelection) {
                            ForEach(Array(titles.enumerated()), id: \.offset) { index, title in Text(title).tag(index) }
                        }
                        .pickerStyle(.menu)
                        .accessibilityLabel(pickerLabel)
                    }
                }
                children(node, "tab:\(clampedTab)")
            }
            .onChange(of: titles.count) { _, newCount in
                let upperBound = max(1, newCount) - 1
                let clamped = min(max(selectedTab, 0), upperBound)
                if selectedTab != clamped {
                    selectedTab = clamped
                }
            }
        case "Modal":
            if presentationOnly {
                children(node, "trigger", presentationOnly: true)
            } else {
                Button { present(id) } label: {
                    children(node, "trigger", presentationOnly: true).allowsHitTesting(false)
                        .frame(minHeight: controlHeight).contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
        case "Table":
            if let columns = parseTableColumns(node.props["columns"]), !columns.isEmpty {
                let rows = parseTableRows(node.props["rows"], columns: columns)
                let sortable = scalar(node.props["sortable"], as: Bool.self) ?? true
                let searchable = scalar(node.props["searchable"], as: Bool.self) ?? false
                let compact = scalar(node.props["compact"], as: Bool.self) ?? false
                let caption = node.props["caption"]?.journalString
                AppleUITableView(
                    columns: columns,
                    rows: rows,
                    sortable: sortable,
                    searchable: searchable,
                    compact: compact,
                    caption: caption,
                    isStreaming: isStreamingActive,
                    fontScale: fontScale
                )
                .id(node.instance_id)
            } else {
                AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidTable", defaultValue: "Table columns are missing or invalid."))
            }
        case "Chart":
            let chartType = node.props["chartType"]?.journalString ?? "bar"
            let title = node.props["title"]?.journalString
            let unit = node.props["unit"]?.journalString
            let defaultLegend = (chartType == "pie" || chartType == "donut")
            let showLegend = scalar(node.props["showLegend"], as: Bool.self) ?? defaultLegend
            if let series = parseChartSeries(
                node.props["series"],
                labels: node.props["labels"],
                values: node.props["values"]
            ), !series.isEmpty {
                AppleUIChartView(
                    chartType: chartType,
                    title: title,
                    series: series,
                    unit: unit,
                    showLegend: showLegend
                )
            } else {
                AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidChart", defaultValue: "Chart series data is missing or invalid."))
            }
        case "Metric":
            let metricLabel = node.props["label"]?.journalString ?? ""
            let metricValue = displayString(node.props["value"])
            let metricDelta = node.props["delta"].map { displayString($0) }
            let metricTrend = node.props["trend"]?.journalString ?? "neutral"
            let metricCaption = node.props["caption"]?.journalString
            if metricLabel.isEmpty && metricValue.isEmpty {
                AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidMetric", defaultValue: "Metric value is missing."))
            } else {
                AppleUIMetricView(
                    label: metricLabel,
                    value: metricValue,
                    delta: metricDelta,
                    trend: metricTrend,
                    caption: metricCaption
                )
            }
        case "Badge":
            let badgeText = displayString(node.props["text"])
            let badgeTone = node.props["tone"]?.journalString ?? "neutral"
            if badgeText.isEmpty {
                AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidBadge", defaultValue: "Badge text is missing."))
            } else {
                AppleUIBadgeView(text: badgeText, tone: badgeTone)
            }
        case "Progress":
            let rawValue = numericDouble(node.props["value"])
            let rawMax = numericDouble(node.props["max"]) ?? 100
            let progressLabel = node.props["label"]?.journalString
            let showPercent = scalar(node.props["showPercent"], as: Bool.self) ?? true
            let progressTone = node.props["tone"]?.journalString ?? "accent"
            if let val = rawValue, val.isFinite, rawMax.isFinite, rawMax > 0 {
                AppleUIProgressView(
                    value: val,
                    maxValue: rawMax,
                    label: progressLabel,
                    showPercent: showPercent,
                    tone: progressTone
                )
            } else {
                AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidProgress", defaultValue: "Progress value is invalid."))
            }
        case "Accordion":
            let title = node.props["title"]?.journalString ?? label(node)
            let subtitle = node.props["subtitle"]?.journalString
            let defaultExpanded = scalar(node.props["defaultExpanded"], as: Bool.self) ?? false
            let slotName = (node.slots["child"]?.isEmpty == false) ? "child" : "children"
            AppleUIAccordionView(
                title: title.isEmpty ? String(localized: "a2ui.accordion.details", defaultValue: "Details") : title,
                subtitle: subtitle,
                defaultExpanded: defaultExpanded,
                fontScale: fontScale
            ) {
                VStack(alignment: .leading, spacing: 10) {
                    children(node, slotName)
                }
            }
            .id(node.instance_id)
        case "Callout":
            let calloutTitle = node.props["title"]?.journalString
            let calloutText = node.props["text"]?.journalString ?? ""
            let calloutTone = node.props["tone"]?.journalString ?? "info"
            if (calloutTitle ?? "").isEmpty && calloutText.isEmpty {
                AppleUIInlineErrorCaption(message: String(localized: "a2ui.error.invalidCallout", defaultValue: "Callout content is missing."))
            } else {
                AppleUICalloutView(
                    title: calloutTitle,
                    text: calloutText,
                    tone: calloutTone,
                    fontScale: fontScale
                )
            }
        default:
            Text("\(String(localized: "a2ui.component.unsupported", defaultValue: "Component unavailable:")) \(node.component)")
                .foregroundStyle(.secondary)
        }
        }
    }

    private func children(_ node: AppleUINode<JSON>, _ slot: String, presentationOnly labelOnly: Bool = false, weighted: Bool = false) -> some View {
        let childIDs = node.slots[slot] ?? []
        let equalizeRowChildren: Bool = {
            guard weighted, node.component == "Row", !childIDs.isEmpty else { return false }
            let allStretchable = childIDs.allSatisfy { childID in
                guard let childNode = snapshot.nodes[childID] else { return false }
                return childNode.component == "Metric" || childNode.component == "Card"
            }
            guard allStretchable else { return false }
            let anyExplicitWeight = childIDs.contains { childID in
                (scalar(snapshot.nodes[childID]?.props["weight"], as: Double.self) ?? 0) > 0
            }
            return !anyExplicitWeight
        }()
        return ForEach(Array(childIDs.enumerated()), id: \.element) { index, child in
            let explicitWeight = scalar(snapshot.nodes[child]?.props["weight"], as: Double.self) ?? 0
            let resolvedWeight: CGFloat = weighted ? (equalizeRowChildren ? 1 : CGFloat(explicitWeight)) : 0
            // Type erasure breaks the recursive opaque View type, not identity.
            AnyView(AppleUINodeView(id: child, snapshot: snapshot, value: value,
                edit: edit, dispatch: dispatch, present: present, depth: depth + 1,
                presentationOnly: presentationOnly || labelOnly, actionsDisabled: actionsDisabled,
                isStreaming: isStreamingActive, staggerIndex: index,
                onTextFocusChanged: onTextFocusChanged))
                .layoutValue(key: AppleUIChildWeight.self, value: resolvedWeight)
        }
    }
    private func binding<T: Codable>(_ node: AppleUINode<JSON>, default fallback: T) -> Binding<T> {
        Binding(get: { scalar(value(id, "value", node.props["value"]), as: T.self) ?? fallback },
            set: { newValue in if let encoded = encode(newValue) { edit(id, "value", encoded) } })
    }
    private func numericBinding(_ node: AppleUINode<JSON>) -> Binding<String> {
        Binding(
            get: {
                if let numericDraft { return numericDraft }
                let current = value(id, "value", node.props["value"])
                if let str = scalar(current, as: String.self) { return str }
                if let intVal = scalar(current, as: Int64.self) { return String(intVal) }
                if let doubleVal = scalar(current, as: Double.self) {
                    if doubleVal.isFinite,
                       doubleVal.truncatingRemainder(dividingBy: 1) == 0,
                       doubleVal >= Double(Int64.min),
                       doubleVal <= Double(Int64.max) {
                        return String(Int64(doubleVal))
                    }
                    return String(doubleVal)
                }
                return ""
            },
            set: { newValue in
                numericDraft = newValue
                let trimmed = newValue.trimmingCharacters(in: .whitespacesAndNewlines)
                if trimmed.isEmpty {
                    if let encoded = encode("") { edit(id, "value", encoded) }
                } else if let intVal = Int64(trimmed), let encoded = encode(intVal) {
                    edit(id, "value", encoded)
                } else if let doubleVal = Self.parseNumeric(trimmed), doubleVal.isFinite, let encoded = encode(doubleVal) {
                    edit(id, "value", encoded)
                } else if let encoded = encode(newValue) {
                    edit(id, "value", encoded)
                }
            }
        )
    }
    private static func parseNumeric(_ text: String) -> Double? {
        if let direct = Double(text) { return direct }
        let scanner = Scanner(string: text)
        scanner.locale = Locale.current
        if let decimal = scanner.scanDecimal(), scanner.isAtEnd {
            return NSDecimalNumber(decimal: decimal).doubleValue
        }
        return nil
    }
    private func encode<T: Encodable>(_ value: T) -> JSON? {
        guard let data = try? JSONEncoder().encode(value) else { return nil }
        return try? JSONDecoder().decode(JSON.self, from: data)
    }
    private func scalar<T: Decodable>(_ value: JSON?, as type: T.Type) -> T? {
        guard let value, !value.journalIsNull else { return nil }
        if type == String.self { return value.journalString as? T }
        if type == Bool.self { return value.journalBool as? T }
        if type == Double.self { return value.journalDouble as? T }
        if type == Int64.self { return value.journalInt64 as? T }
        guard let data = try? JSONEncoder().encode(value) else { return nil }
        return try? JSONDecoder().decode(type, from: data)
    }
    private func numericDouble(_ value: JSON?) -> Double? {
        guard let value, !value.journalIsNull else { return nil }
        if let d = value.journalDouble, d.isFinite { return d }
        if let s = value.journalString?.trimmingCharacters(in: .whitespacesAndNewlines),
           let d = Double(s), d.isFinite { return d }
        return nil
    }
    private func displayString(_ value: JSON?) -> String {
        guard let value, !value.journalIsNull else { return "" }
        if let s = value.journalString { return s }
        if let b = value.journalBool { return b ? "true" : "false" }
        if let i = value.journalInt64 { return String(i) }
        if let d = value.journalDouble, d.isFinite {
            if d.truncatingRemainder(dividingBy: 1) == 0,
               d >= Double(Int64.min), d <= Double(Int64.max) {
                return String(Int64(d))
            }
            return String(format: "%g", d)
        }
        return ""
    }
    private func parseTableColumns(_ value: JSON?) -> [AppleUITableColumn]? {
        guard let array = value?.journalArray else { return nil }
        var result: [AppleUITableColumn] = []
        for (index, item) in array.enumerated() {
            if let obj = item.journalObject {
                let key = obj["key"]?.journalString ?? obj["label"]?.journalString ?? "col_\(index)"
                let label = obj["label"]?.journalString ?? key
                let align = obj["align"]?.journalString ?? "leading"
                let sortable = scalar(obj["sortable"], as: Bool.self) ?? true
                result.append(AppleUITableColumn(key: key, label: label, align: align, sortable: sortable))
            } else if let str = item.journalString, !str.isEmpty {
                result.append(AppleUITableColumn(key: str, label: str, align: "leading", sortable: true))
            }
        }
        return result
    }
    private func parseTableRows(_ value: JSON?, columns: [AppleUITableColumn]) -> [AppleUITableRow] {
        guard let array = value?.journalArray else { return [] }
        return array.enumerated().compactMap { index, item in
            if let obj = item.journalObject {
                var cells: [String: AppleUITableCell] = [:]
                for col in columns {
                    let raw = obj[col.key]
                    cells[col.key] = AppleUITableCell(text: displayString(raw), numericValue: numericDouble(raw))
                }
                return AppleUITableRow(id: index, cells: cells)
            } else if let rowArr = item.journalArray {
                var cells: [String: AppleUITableCell] = [:]
                for (colIdx, col) in columns.enumerated() {
                    let raw = colIdx < rowArr.count ? rowArr[colIdx] : nil
                    cells[col.key] = AppleUITableCell(text: displayString(raw), numericValue: numericDouble(raw))
                }
                return AppleUITableRow(id: index, cells: cells)
            }
            return nil
        }
    }
    private func parseChartSeries(
        _ value: JSON?,
        labels: JSON? = nil,
        values: JSON? = nil
    ) -> [AppleUIChartDatum]? {
        if let array = value?.journalArray {
            var items: [AppleUIChartDatum] = []
            for (index, item) in array.enumerated() {
                guard let obj = item.journalObject,
                      let num = numericDouble(obj["value"]),
                      num.isFinite else { continue }
                let label = obj["label"]?.journalString ?? "#\(index + 1)"
                let colorSpec = obj["color"]?.journalString
                items.append(AppleUIChartDatum(id: index, label: label, value: num, colorSpec: colorSpec))
            }
            if !items.isEmpty {
                return items
            }
        }
        if let valueArray = values?.journalArray, !valueArray.isEmpty {
            let labelArray = labels?.journalArray ?? []
            var items: [AppleUIChartDatum] = []
            for (index, rawVal) in valueArray.enumerated() {
                guard let num = numericDouble(rawVal), num.isFinite else { continue }
                let rawLabel = index < labelArray.count ? displayString(labelArray[index]) : ""
                let label = rawLabel.isEmpty ? "#\(index + 1)" : rawLabel
                items.append(AppleUIChartDatum(id: index, label: label, value: num, colorSpec: nil))
            }
            if !items.isEmpty {
                return items
            }
        }
        return nil
    }
    private func label(_ node: AppleUINode<JSON>) -> String {
        node.props["label"]?.journalString ?? node.props["ariaLabel"]?.journalString ?? ""
    }
    private func textFont(_ variant: String?) -> Font {
        #if os(macOS)
        switch variant?.lowercased() {
        case "h1": .system(size: 21 * fontScale, weight: .bold)
        case "title", "h2": .system(size: 17.5 * fontScale, weight: .semibold)
        case "heading", "h3": .system(size: 15.5 * fontScale, weight: .semibold)
        case "h4", "h5", "h6": .system(size: 14.5 * fontScale, weight: .semibold)
        case "subtitle": .system(size: 13.5 * fontScale, weight: .regular)
        case "caption": .system(size: 12.5 * fontScale, weight: .regular)
        default: .system(size: 14 * fontScale, weight: .regular)
        }
        #else
        switch variant?.lowercased() {
        case "h1": .system(size: 22 * fontScale, weight: .bold)
        case "title", "h2": .system(size: 18.5 * fontScale, weight: .semibold)
        case "heading", "h3": .system(size: 16.5 * fontScale, weight: .semibold)
        case "h4", "h5", "h6": .system(size: 15.5 * fontScale, weight: .semibold)
        case "subtitle": .system(size: 14 * fontScale, weight: .regular)
        case "caption": .system(size: 13 * fontScale, weight: .regular)
        default: .system(size: 15 * fontScale, weight: .regular)
        }
        #endif
    }
    private func isSecondaryTextVariant(_ variant: String?) -> Bool {
        switch variant?.lowercased() {
        case "subtitle", "caption": true
        default: false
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
            case "none": return 0
            case "xs": return 6
            case "sm": return 8
            case "md": return 14
            case "lg": return 20
            case "xl": return 26
            default:
                if let num = Double(str), num.isFinite {
                    return CGFloat(min(max(num, 0), 64))
                }
                return 12
            }
        }
        if let num = numericDouble(value), num.isFinite {
            return CGFloat(min(max(num, 0), 64))
        }
        return 12
    }
    private var controlHeight: CGFloat {
        #if os(iOS)
        44
        #else
        28
        #endif
    }
}

private struct AppleUIButtonStyle: ButtonStyle {
    let variant: String
    var fontScale: CGFloat = 1
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        AppleUIButtonBody(
            label: configuration.label,
            variant: variant,
            fontScale: fontScale,
            isPressed: configuration.isPressed,
            isEnabled: isEnabled
        )
    }
}

private struct AppleUIButtonBody<Label: View>: View {
    let label: Label
    let variant: String
    var fontScale: CGFloat = 1
    let isPressed: Bool
    let isEnabled: Bool
    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false

    private var isDestructive: Bool {
        variant == "destructive" || variant == "danger"
    }

    private var foregroundColor: Color {
        if variant == "primary" {
            return Color("NolaOnAccent")
        }
        if isDestructive {
            return Color("NolaDanger")
        }
        if variant == "borderless" {
            return Color("AccentColor")
        }
        return .primary
    }

    private var fillColor: Color {
        if variant == "primary" {
            if isEnabled && isPressed {
                return Color("AccentColor").opacity(0.82)
            }
            if isEnabled && isHovered {
                return Color("AccentColor").opacity(0.90)
            }
            return Color("AccentColor")
        }
        if isDestructive {
            return Color("NolaDanger").opacity(
                colorScheme == .dark
                    ? (isEnabled && isPressed ? 0.24 : (isEnabled && isHovered ? 0.18 : 0.12))
                    : (isEnabled && isPressed ? 0.18 : (isEnabled && isHovered ? 0.13 : 0.08))
            )
        }
        if variant == "borderless" {
            if isEnabled && isPressed {
                return Color.primary.opacity(0.10)
            }
            if isEnabled && isHovered {
                return Color.primary.opacity(0.06)
            }
            return Color.clear
        }
        if colorScheme == .dark {
            if isEnabled && isPressed { return Color.primary.opacity(0.15) }
            if isEnabled && isHovered { return Color.primary.opacity(0.12) }
            return Color.primary.opacity(0.08)
        }
        if isEnabled && isPressed { return Color.black.opacity(0.10) }
        if isEnabled && isHovered { return Color.black.opacity(0.08) }
        return Color.black.opacity(0.05)
    }

    private var borderColor: Color {
        if variant == "primary" || variant == "borderless" {
            return Color.clear
        }
        if isDestructive {
            return Color("NolaDanger").opacity(isEnabled && isHovered ? 0.45 : 0.30)
        }
        return Color("NolaDivider")
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        label
            .font(.system(size: 14 * fontScale, weight: (variant == "primary" || isDestructive) ? .semibold : .medium))
            .foregroundStyle(foregroundColor)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .background(shape.fill(fillColor))
            .overlay(shape.strokeBorder(borderColor, lineWidth: 1))
            .contentShape(shape)
            .opacity(isEnabled ? 1 : 0.45)
            .onHover { isHovered = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .animation(.easeOut(duration: 0.12), value: isHovered)
            .animation(.easeOut(duration: 0.10), value: isPressed)
    }
}

private struct AppleUIFlowLayout: Layout {
    var spacing: CGFloat = 8
    var lineSpacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxWidth = (proposal.width?.isFinite == true && proposal.width! > 0)
            ? proposal.width!
            : CGFloat.infinity
        let rows = computeRows(maxWidth: maxWidth, subviews: subviews)
        let totalHeight = rows.enumerated().reduce(CGFloat(0)) { partial, pair in
            partial + pair.element.height + (pair.offset > 0 ? lineSpacing : 0)
        }
        let contentWidth = rows.map(\.width).max() ?? 0
        let finalWidth = maxWidth.isFinite ? maxWidth : contentWidth
        return CGSize(width: finalWidth, height: totalHeight)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let maxWidth = bounds.width > 0 ? bounds.width : CGFloat.infinity
        let rows = computeRows(maxWidth: maxWidth, subviews: subviews)
        var y = bounds.minY
        for row in rows {
            var x = bounds.minX
            for item in row.items {
                let itemY = y + (row.height - item.size.height) / 2
                subviews[item.index].place(
                    at: CGPoint(x: x, y: itemY),
                    anchor: .topLeading,
                    proposal: ProposedViewSize(width: item.size.width, height: item.size.height)
                )
                x += item.size.width + spacing
            }
            y += row.height + lineSpacing
        }
    }

    private struct RowItem {
        let index: Int
        let size: CGSize
    }

    private struct Row {
        var items: [RowItem] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func computeRows(maxWidth: CGFloat, subviews: Subviews) -> [Row] {
        guard !subviews.isEmpty else { return [] }
        let childProposal = ProposedViewSize(width: maxWidth.isFinite ? maxWidth : nil, height: nil)
        var rows: [Row] = []
        var current = Row()

        for (index, subview) in subviews.enumerated() {
            let measured = subview.sizeThatFits(childProposal)
            let clampedWidth = maxWidth.isFinite ? min(measured.width, maxWidth) : measured.width
            let size = CGSize(width: clampedWidth, height: measured.height)

            if !current.items.isEmpty && current.width + spacing + size.width > maxWidth {
                rows.append(current)
                current = Row()
            }
            if !current.items.isEmpty {
                current.width += spacing
            }
            current.items.append(RowItem(index: index, size: size))
            current.width += size.width
            current.height = max(current.height, size.height)
        }
        if !current.items.isEmpty {
            rows.append(current)
        }
        return rows
    }
}

private struct AppleUIChoiceOptionButtonStyle: ButtonStyle {
    let isSelected: Bool
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        AppleUIChoiceOptionButtonBody(
            label: configuration.label,
            isSelected: isSelected,
            isPressed: configuration.isPressed,
            isEnabled: isEnabled
        )
    }
}

private struct AppleUIChoiceOptionButtonBody<Label: View>: View {
    let label: Label
    let isSelected: Bool
    let isPressed: Bool
    let isEnabled: Bool
    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false

    private var accent: AppleUISemanticToneColors {
        appleUISemanticToneColors(tone: "accent", colorScheme: colorScheme)
    }

    private var foregroundColor: Color {
        if isSelected {
            return accent.foreground
        }
        return colorScheme == .dark ? Color.white.opacity(0.90) : Color.primary
    }

    private var fillColor: Color {
        if isSelected {
            if isEnabled && isPressed {
                return accent.solid.opacity(colorScheme == .dark ? 0.28 : 0.18)
            }
            if isEnabled && isHovered {
                return accent.solid.opacity(colorScheme == .dark ? 0.22 : 0.14)
            }
            return accent.solid.opacity(colorScheme == .dark ? 0.16 : 0.10)
        }
        if colorScheme == .dark {
            if isEnabled && isPressed { return Color.white.opacity(0.11) }
            if isEnabled && isHovered { return Color.white.opacity(0.08) }
            return Color.white.opacity(0.045)
        }
        if isEnabled && isPressed { return Color.black.opacity(0.075) }
        if isEnabled && isHovered { return Color.black.opacity(0.05) }
        return Color.black.opacity(0.025)
    }

    private var borderColor: Color {
        if isSelected {
            return accent.solid.opacity(colorScheme == .dark ? 0.72 : 0.65)
        }
        return appleUICardBorder(colorScheme)
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        label
            .foregroundStyle(foregroundColor)
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .background(shape.fill(fillColor))
            .overlay(shape.strokeBorder(borderColor, lineWidth: isSelected ? 1.25 : 1))
            .contentShape(shape)
            .opacity(isEnabled ? 1 : 0.45)
            .onHover { isHovered = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .animation(.easeOut(duration: 0.12), value: isHovered)
            .animation(.easeOut(duration: 0.10), value: isPressed)
    }
}

private struct AppleUITextFieldSurface: ViewModifier {
    var isFocused: Bool = false
    var fontScale: CGFloat = 1
    @Environment(\.colorScheme) private var colorScheme

    @ViewBuilder func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        let accent = appleUISemanticToneColors(tone: "accent", colorScheme: colorScheme)
        let fill = colorScheme == .dark ? Color.white.opacity(0.05) : Color("NolaSurfaceRaised")
        let border = isFocused ? accent.solid.opacity(0.75) : appleUICardBorder(colorScheme)
        content
            .textFieldStyle(.plain)
            .font(.system(size: 14 * fontScale))
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(fill, in: shape)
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

/// Keeps the wire value a string, accepting incomplete native editing buffers.
/// Validation occurs on commit; marked IME text is never rewritten by a binding.
final class AppleUINumberFormatter: Formatter {
    override func string(for obj: Any?) -> String? { obj as? String }
    override func getObjectValue(_ obj: AutoreleasingUnsafeMutablePointer<AnyObject?>?, for string: String,
                                errorDescription error: AutoreleasingUnsafeMutablePointer<NSString?>?) -> Bool {
        let trimmed = string.trimmingCharacters(in: .whitespacesAndNewlines)
        let scanner = Scanner(string: trimmed)
        scanner.locale = Locale.current
        let parsed = scanner.scanDecimal()
        guard trimmed.isEmpty || (parsed != nil && scanner.isAtEnd) else {
            error?.pointee = String(localized: "Enter a number") as NSString
            return false
        }
        obj?.pointee = string as NSString
        return true
    }
    override func isPartialStringValid(_ partialString: String,
                                      newEditingString: AutoreleasingUnsafeMutablePointer<NSString?>?,
                                      errorDescription: AutoreleasingUnsafeMutablePointer<NSString?>?) -> Bool { true }
}

// MARK: - Inline Markdown, Wave Reveal & Error Boundary

private struct AppleUIWaveRevealModifier: ViewModifier {
    let active: Bool
    let staggerIndex: Int
    @State private var revealed: Bool

    init(active: Bool, staggerIndex: Int) {
        self.active = active
        self.staggerIndex = staggerIndex
        _revealed = State(initialValue: !active)
    }

    func body(content: Content) -> some View {
        content
            .opacity(revealed ? 1.0 : 0.08)
            .offset(y: revealed ? 0 : 5)
            .onAppear {
                guard !revealed else { return }
                let delay = Double(min(max(staggerIndex, 0), 8)) * 0.025
                withAnimation(.easeOut(duration: AppleStreamingRevealTiming.duration).delay(delay)) {
                    revealed = true
                }
            }
            .onChange(of: active) { _, isActive in
                if !isActive && !revealed {
                    withAnimation(.easeOut(duration: AppleStreamingRevealTiming.completionDuration)) {
                        revealed = true
                    }
                }
            }
    }
}

private final class AppleUIMarkdownCacheEntry: NSObject {
    let attributed: AttributedString
    init(_ attributed: AttributedString) {
        self.attributed = attributed
    }
}

private enum AppleUIMarkdownCache {
    private static let storage: NSCache<NSString, AppleUIMarkdownCacheEntry> = {
        let cache = NSCache<NSString, AppleUIMarkdownCacheEntry>()
        cache.countLimit = 512
        cache.totalCostLimit = 2 * 1024 * 1024
        return cache
    }()

    static func attributed(_ raw: String) -> AttributedString {
        guard !raw.isEmpty else { return AttributedString() }
        let key = raw as NSString
        if let hit = storage.object(forKey: key) {
            return hit.attributed
        }
        let parsed = (try? AttributedString(
            markdown: raw,
            options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        )) ?? AttributedString(raw)
        storage.setObject(AppleUIMarkdownCacheEntry(parsed), forKey: key, cost: max(64, raw.utf8.count))
        return parsed
    }
}

private func appleUIMarkdownAttributed(_ raw: String) -> AttributedString {
    AppleUIMarkdownCache.attributed(raw)
}

private func appleUISlice(_ value: AttributedString, range: Range<Int>) -> Text {
    let lower = value.characters.index(value.startIndex, offsetBy: range.lowerBound)
    let upper = value.characters.index(value.startIndex, offsetBy: range.upperBound)
    return Text(AttributedString(value[lower..<upper]))
}

private func appleUIMarkdownText(_ attributed: AttributedString, reveals: [AppleInlineAppendRevealState.Segment]) -> Text {
    guard !reveals.isEmpty else {
        return Text(attributed)
    }
    let totalCount = attributed.characters.count
    guard totalCount > 0 else { return Text(attributed) }
    var output = Text("")
    var cursor = 0
    for reveal in reveals where reveal.range.overlaps(0..<totalCount) {
        let lower = max(cursor, reveal.range.lowerBound)
        let upper = min(totalCount, reveal.range.upperBound)
        if cursor < lower {
            output = output + appleUISlice(attributed, range: cursor..<lower)
        }
        if lower < upper {
            output = output + appleUISlice(attributed, range: lower..<upper)
                .customAttribute(ApplePhraseRevealAttribute(id: reveal.id))
        }
        cursor = max(cursor, upper)
    }
    if cursor < totalCount {
        output = output + appleUISlice(attributed, range: cursor..<totalCount)
    }
    return output
}

private func appleUIMarkdownText(_ raw: String) -> Text {
    guard !raw.isEmpty else { return Text(raw) }
    return Text(appleUIMarkdownAttributed(raw))
}

private struct AppleUIInlineErrorCaption: View {
    let message: String
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "exclamationmark.circle.fill")
                .font(.caption)
                .foregroundStyle(Color("NolaDanger"))
            Text(message)
                .font(.caption)
                .foregroundStyle(Color("NolaDanger"))
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(
            Color("NolaDanger").opacity(colorScheme == .dark ? 0.16 : 0.09),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(Color("NolaDanger").opacity(colorScheme == .dark ? 0.34 : 0.22), lineWidth: 1)
        )
    }
}

// MARK: - Tone & Palette Helpers

private struct AppleUISemanticToneColors {
    let solid: Color
    let gradientEnd: Color
    let foreground: Color
    let background: Color
    let border: Color
}

private func appleUICardBorder(_ colorScheme: ColorScheme) -> Color {
    colorScheme == .dark ? Color.white.opacity(0.085) : Color.black.opacity(0.075)
}

private func appleUICardShadow(_ colorScheme: ColorScheme) -> Color {
    colorScheme == .dark ? .clear : Color.black.opacity(0.035)
}

private func appleUIChartPalette(for colorScheme: ColorScheme) -> [Color] {
    if colorScheme == .dark {
        return [
            Color(red: 0.486, green: 0.608, blue: 1.000), // Soft Periwinkle (#7C9BFF)
            Color(red: 0.361, green: 0.796, blue: 0.722), // Soft Mint Teal (#5CCBB8)
            Color(red: 0.929, green: 0.702, blue: 0.380), // Soft Honey Amber (#EDB361)
            Color(red: 0.698, green: 0.588, blue: 1.000), // Soft Lavender (#B296FF)
            Color(red: 0.933, green: 0.549, blue: 0.565), // Soft Coral Rose (#EE8C90)
            Color(red: 0.580, green: 0.639, blue: 0.722), // Soft Slate (#94A3B8)
        ]
    }
    return [
        Color(red: 0.310, green: 0.420, blue: 0.929), // Indigo Slate (#4F6BED)
        Color(red: 0.165, green: 0.616, blue: 0.561), // Sage Teal (#2A9D8F)
        Color(red: 0.851, green: 0.541, blue: 0.169), // Warm Amber (#D98A2B)
        Color(red: 0.545, green: 0.424, blue: 0.878), // Dusty Plum (#8B6CE0)
        Color(red: 0.831, green: 0.400, blue: 0.416), // Terracotta Rose (#D4666A)
        Color(red: 0.392, green: 0.455, blue: 0.545), // Cool Steel (#64748B)
    ]
}

private func appleUISemanticToneColors(tone: String, colorScheme: ColorScheme) -> AppleUISemanticToneColors {
    let isDark = colorScheme == .dark
    let palette = appleUIChartPalette(for: colorScheme)

    switch tone.lowercased() {
    case "accent", "info":
        let solid = palette[0]
        let gradientEnd = isDark
            ? Color(red: 0.612, green: 0.710, blue: 1.000)
            : Color(red: 0.412, green: 0.518, blue: 0.961)
        let foreground = isDark
            ? Color(red: 0.608, green: 0.706, blue: 1.000)
            : Color(red: 0.224, green: 0.325, blue: 0.820)
        return AppleUISemanticToneColors(
            solid: solid,
            gradientEnd: gradientEnd,
            foreground: foreground,
            background: solid.opacity(isDark ? 0.13 : 0.08),
            border: solid.opacity(isDark ? 0.28 : 0.24)
        )
    case "success":
        let solid = palette[1]
        let gradientEnd = isDark
            ? Color(red: 0.482, green: 0.855, blue: 0.792)
            : Color(red: 0.231, green: 0.710, blue: 0.651)
        let foreground = isDark
            ? Color(red: 0.451, green: 0.851, blue: 0.784)
            : Color(red: 0.114, green: 0.478, blue: 0.431)
        return AppleUISemanticToneColors(
            solid: solid,
            gradientEnd: gradientEnd,
            foreground: foreground,
            background: solid.opacity(isDark ? 0.13 : 0.08),
            border: solid.opacity(isDark ? 0.28 : 0.25)
        )
    case "warning":
        let solid = palette[2]
        let gradientEnd = isDark
            ? Color(red: 0.961, green: 0.780, blue: 0.518)
            : Color(red: 0.902, green: 0.635, blue: 0.278)
        let foreground = isDark
            ? Color(red: 0.957, green: 0.757, blue: 0.471)
            : Color(red: 0.639, green: 0.384, blue: 0.078)
        return AppleUISemanticToneColors(
            solid: solid,
            gradientEnd: gradientEnd,
            foreground: foreground,
            background: solid.opacity(isDark ? 0.14 : 0.09),
            border: solid.opacity(isDark ? 0.30 : 0.26)
        )
    case "danger", "error", "destructive":
        let solid = palette[4]
        let gradientEnd = isDark
            ? Color(red: 0.961, green: 0.651, blue: 0.663)
            : Color(red: 0.878, green: 0.494, blue: 0.510)
        let foreground = isDark
            ? Color(red: 0.957, green: 0.627, blue: 0.643)
            : Color(red: 0.702, green: 0.259, blue: 0.278)
        return AppleUISemanticToneColors(
            solid: solid,
            gradientEnd: gradientEnd,
            foreground: foreground,
            background: solid.opacity(isDark ? 0.13 : 0.08),
            border: solid.opacity(isDark ? 0.28 : 0.24)
        )
    default:
        let solid = palette[5]
        let gradientEnd = isDark
            ? Color(red: 0.667, green: 0.722, blue: 0.792)
            : Color(red: 0.482, green: 0.545, blue: 0.631)
        let foreground = isDark
            ? Color.white.opacity(0.80)
            : Color(red: 0.278, green: 0.333, blue: 0.412)
        return AppleUISemanticToneColors(
            solid: solid,
            gradientEnd: gradientEnd,
            foreground: foreground,
            background: isDark ? Color.white.opacity(0.08) : Color.black.opacity(0.045),
            border: isDark ? Color.white.opacity(0.16) : Color.black.opacity(0.12)
        )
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
            if raw.hasPrefix("#") {
                let hex = String(raw.dropFirst())
                if let rgb = UInt64(hex, radix: 16) {
                    switch hex.count {
                    case 3:
                        let r = Double((rgb & 0xF00) >> 8) / 15.0
                        let g = Double((rgb & 0x0F0) >> 4) / 15.0
                        let b = Double(rgb & 0x00F) / 15.0
                        return Color(red: r, green: g, blue: b)
                    case 6:
                        let r = Double((rgb & 0xFF0000) >> 16) / 255.0
                        let g = Double((rgb & 0x00FF00) >> 8) / 255.0
                        let b = Double(rgb & 0x0000FF) / 255.0
                        return Color(red: r, green: g, blue: b)
                    case 8:
                        let r = Double((rgb & 0xFF000000) >> 24) / 255.0
                        let g = Double((rgb & 0x00FF0000) >> 16) / 255.0
                        let b = Double((rgb & 0x0000FF00) >> 8) / 255.0
                        let a = Double(rgb & 0x000000FF) / 255.0
                        return Color(red: r, green: g, blue: b, opacity: a)
                    default:
                        break
                    }
                }
            }
        }
    }
    return palette[abs(fallbackIndex) % palette.count]
}

private func appleUIFormatMetricNumber(_ value: Double, unit: String?) -> String {
    let base: String
    if value.isFinite, value.truncatingRemainder(dividingBy: 1) == 0,
       abs(value) <= Double(Int64.max / 2) {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        formatter.maximumFractionDigits = 0
        base = formatter.string(from: NSNumber(value: Int64(value))) ?? String(Int64(value))
    } else if value.isFinite {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        formatter.maximumFractionDigits = 2
        base = formatter.string(from: NSNumber(value: value)) ?? String(format: "%.2f", value)
    } else {
        base = "0"
    }
    guard let unit, !unit.isEmpty else { return base }
    if unit == "%" || unit == "°" {
        return "\(base)\(unit)"
    }
    return "\(base) \(unit)"
}

// MARK: - 1. Table Primitive

private struct AppleUITableColumn: Identifiable, Hashable {
    var id: String { key }
    let key: String
    let label: String
    let align: String
    let sortable: Bool

    var textAlignment: Alignment {
        switch align.lowercased() {
        case "right", "trailing": return .trailing
        case "center": return .center
        default: return .leading
        }
    }
}

private struct AppleUITableCell: Hashable {
    let text: String
    let numericValue: Double?
}

private struct AppleUITableRow: Identifiable, Hashable {
    let id: Int
    let cells: [String: AppleUITableCell]
}

private struct AppleUITableView: View {
    let columns: [AppleUITableColumn]
    let rows: [AppleUITableRow]
    let sortable: Bool
    let searchable: Bool
    let compact: Bool
    let caption: String?
    var isStreaming: Bool = false
    var fontScale: CGFloat = 1

    @State private var sortColumnKey: String?
    @State private var sortAscending = true
    @State private var searchQuery = ""
    @State private var containerWidth: CGFloat = 0
    @Environment(\.colorScheme) private var colorScheme

    private var filteredAndSortedRows: [AppleUITableRow] {
        let trimmedQuery = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        let filtered: [AppleUITableRow]
        if trimmedQuery.isEmpty {
            filtered = rows
        } else {
            filtered = rows.filter { row in
                columns.contains { col in
                    (row.cells[col.key]?.text ?? "").localizedCaseInsensitiveContains(trimmedQuery)
                }
            }
        }

        guard let sortKey = sortColumnKey,
              columns.contains(where: { $0.key == sortKey && sortable && $0.sortable }) else {
            return filtered
        }

        return filtered.sorted { lhs, rhs in
            let leftCell = lhs.cells[sortKey]
            let rightCell = rhs.cells[sortKey]
            let comparison: ComparisonResult
            if let ln = leftCell?.numericValue, let rn = rightCell?.numericValue {
                if ln < rn { comparison = .orderedAscending }
                else if ln > rn { comparison = .orderedDescending }
                else { comparison = .orderedSame }
            } else {
                let lt = leftCell?.text ?? ""
                let rt = rightCell?.text ?? ""
                comparison = lt.localizedStandardCompare(rt)
            }
            if comparison == .orderedSame {
                return lhs.id < rhs.id
            }
            return sortAscending ? (comparison == .orderedAscending) : (comparison == .orderedDescending)
        }
    }

    private func columnWidth(for column: AppleUITableColumn) -> CGFloat {
        let headerLen = column.label.count
        let sampleMax = rows.prefix(40).reduce(0) { partial, row in
            max(partial, row.cells[column.key]?.text.count ?? 0)
        }
        let chars = max(headerLen + 3, min(sampleMax, 34))
        let estimated = CGFloat(chars) * (compact ? 7.2 : 8.0) + 28
        return min(max(estimated, 88), 240)
    }

    private func resolvedColumnWidths() -> [String: CGFloat] {
        let naturals = columns.map { ($0.key, columnWidth(for: $0)) }
        let totalNatural = naturals.reduce(CGFloat(0)) { $0 + $1.1 }
        guard containerWidth > 0, totalNatural > 0, totalNatural < containerWidth else {
            return Dictionary(uniqueKeysWithValues: naturals)
        }
        let scale = containerWidth / totalNatural
        return Dictionary(uniqueKeysWithValues: naturals.map { ($0.0, $0.1 * scale) })
    }

    private var verticalPadding: CGFloat { compact ? 7 : 10 }
    private var horizontalPadding: CGFloat { compact ? 10 : 12 }

    var body: some View {
        let displayed = filteredAndSortedRows
        let columnWidths = resolvedColumnWidths()
        let primaryForeground = colorScheme == .dark ? Color.white : Color.primary
        let secondaryForeground = colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary
        let headerFill = colorScheme == .dark ? Color.white.opacity(0.045) : Color.black.opacity(0.03)
        let stripeFill = colorScheme == .dark ? Color.white.opacity(0.022) : Color.black.opacity(0.018)
        let hairline = appleUICardBorder(colorScheme)
        let accentColor = appleUISemanticToneColors(tone: "accent", colorScheme: colorScheme).solid
        let hasCaption = caption?.isEmpty == false

        VStack(alignment: .leading, spacing: 8) {
            if hasCaption || searchable {
                HStack(alignment: .center, spacing: 10) {
                    if let caption, !caption.isEmpty {
                        Text(caption)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(secondaryForeground)
                            .lineLimit(2)
                    }

                    if hasCaption && searchable {
                        Spacer(minLength: 8)
                    }

                    if searchable {
                        HStack(spacing: 6) {
                            Image(systemName: "magnifyingglass")
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(secondaryForeground)
                            TextField(
                                String(localized: "a2ui.table.search", defaultValue: "Filter rows…"),
                                text: $searchQuery
                            )
                            .textFieldStyle(.plain)
                            .font(.caption)
                            if !searchQuery.isEmpty {
                                Button {
                                    searchQuery = ""
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .font(.caption2)
                                        .foregroundStyle(secondaryForeground)
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel(String(localized: "common.clear", defaultValue: "Clear"))
                            }
                        }
                        .padding(.horizontal, 9)
                        .padding(.vertical, 5)
                        .frame(maxWidth: hasCaption ? 190 : .infinity)
                        .background(
                            Color("NolaSurfaceRaised"),
                            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .strokeBorder(hairline, lineWidth: 1)
                        )
                    }
                }
            }

            ScrollView(.horizontal, showsIndicators: true) {
                VStack(alignment: .leading, spacing: 0) {
                    // Header row
                    HStack(spacing: 0) {
                        ForEach(columns) { col in
                            let canSort = sortable && col.sortable
                            let isSorted = sortColumnKey == col.key
                            let width = columnWidths[col.key] ?? columnWidth(for: col)
                            if canSort {
                                Button {
                                    if sortColumnKey == col.key {
                                        sortAscending.toggle()
                                    } else {
                                        sortColumnKey = col.key
                                        sortAscending = true
                                    }
                                } label: {
                                    HStack(spacing: 4) {
                                        if col.textAlignment == .trailing { Spacer(minLength: 0) }
                                        Text(col.label)
                                            .font(.system(size: 12.5 * fontScale, weight: .semibold))
                                            .foregroundStyle(primaryForeground)
                                            .lineLimit(1)
                                        Image(systemName: isSorted ? (sortAscending ? "chevron.up" : "chevron.down") : "chevron.up.chevron.down")
                                            .font(.caption2.weight(.semibold))
                                            .foregroundStyle(isSorted ? accentColor : secondaryForeground.opacity(0.6))
                                        if col.textAlignment == .leading { Spacer(minLength: 0) }
                                    }
                                    .padding(.horizontal, horizontalPadding)
                                    .padding(.vertical, verticalPadding)
                                    .frame(width: width, alignment: col.textAlignment)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                            } else {
                                Text(col.label)
                                    .font(.system(size: 12.5 * fontScale, weight: .semibold))
                                    .foregroundStyle(primaryForeground)
                                    .lineLimit(1)
                                    .padding(.horizontal, horizontalPadding)
                                    .padding(.vertical, verticalPadding)
                                    .frame(width: width, alignment: col.textAlignment)
                            }
                        }
                    }
                    .background(headerFill)

                    Rectangle()
                        .fill(hairline)
                        .frame(height: 1)

                    if displayed.isEmpty {
                        Text(String(localized: "a2ui.table.empty", defaultValue: "No matching rows"))
                            .font(.caption)
                            .foregroundStyle(secondaryForeground)
                            .padding(.horizontal, horizontalPadding)
                            .padding(.vertical, 14)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        ForEach(Array(displayed.enumerated()), id: \.element.id) { rowOffset, row in
                            let rowContent = HStack(spacing: 0) {
                                ForEach(columns) { col in
                                    let cell = row.cells[col.key]
                                    let text = cell?.text ?? ""
                                    let width = columnWidths[col.key] ?? columnWidth(for: col)
                                    Text(text)
                                        .font(.system(size: 13.5 * fontScale))
                                        .monospacedDigit()
                                        .lineSpacing(3)
                                        .foregroundStyle(primaryForeground)
                                        .lineLimit(compact ? 2 : 3)
                                        .textSelection(.enabled)
                                        .padding(.horizontal, horizontalPadding)
                                        .padding(.vertical, verticalPadding)
                                        .frame(width: width, alignment: col.textAlignment)
                                }
                            }
                            .background(rowOffset.isMultiple(of: 2) ? Color.clear : stripeFill)

                            if isStreaming {
                                rowContent.modifier(AppleUIWaveRevealModifier(active: true, staggerIndex: rowOffset))
                            } else {
                                rowContent
                            }
                            if rowOffset < displayed.count - 1 {
                                Rectangle()
                                    .fill(hairline.opacity(0.7))
                                    .frame(height: 0.75)
                            }
                        }
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .background(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(Color("NolaSurfaceRaised"))
                    .shadow(
                        color: appleUICardShadow(colorScheme),
                        radius: colorScheme == .dark ? 0 : 3,
                        x: 0,
                        y: colorScheme == .dark ? 0 : 1
                    )
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(hairline, lineWidth: 1)
            )
            .background(
                GeometryReader { proxy in
                    Color.clear
                        .onAppear { containerWidth = proxy.size.width }
                        .onChange(of: proxy.size.width) { _, newWidth in
                            if abs(containerWidth - newWidth) > 0.5 {
                                containerWidth = newWidth
                            }
                        }
                }
            )
        }
    }
}

// MARK: - 2. Chart Primitive

private struct AppleUIChartDatum: Identifiable, Hashable {
    let id: Int
    let label: String
    let value: Double
    let colorSpec: String?
}

private struct AppleUIPieSliceShape: Shape {
    let startAngle: Angle
    let endAngle: Angle

    func path(in rect: CGRect) -> Path {
        let center = CGPoint(x: rect.midX, y: rect.midY)
        let radius = min(rect.width, rect.height) / 2
        var path = Path()
        path.move(to: center)
        path.addArc(
            center: center,
            radius: radius,
            startAngle: startAngle,
            endAngle: endAngle,
            clockwise: false
        )
        path.closeSubpath()
        return path
    }
}

private struct AppleUIChartView: View {
    let chartType: String
    let title: String?
    let series: [AppleUIChartDatum]
    let unit: String?
    let showLegend: Bool
    @Environment(\.colorScheme) private var colorScheme

    private var normalizedType: String {
        switch chartType.lowercased() {
        case "line", "pie", "donut", "bar": return chartType.lowercased()
        default: return "bar"
        }
    }

    var body: some View {
        let primaryForeground = colorScheme == .dark ? Color.white : Color.primary
        let secondaryForeground = colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary

        VStack(alignment: .leading, spacing: 12) {
            if let title, !title.isEmpty {
                Text(title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(primaryForeground)
            }

            switch normalizedType {
            case "line":
                lineChart(secondaryForeground: secondaryForeground)
            case "pie":
                pieChart(isDonut: false, primaryForeground: primaryForeground, secondaryForeground: secondaryForeground)
            case "donut":
                pieChart(isDonut: true, primaryForeground: primaryForeground, secondaryForeground: secondaryForeground)
            default:
                barChart(secondaryForeground: secondaryForeground)
            }

            if showLegend {
                legendView(primaryForeground: primaryForeground, secondaryForeground: secondaryForeground)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(Color("NolaSurfaceRaised"))
                .shadow(
                    color: appleUICardShadow(colorScheme),
                    radius: colorScheme == .dark ? 0 : 3,
                    x: 0,
                    y: colorScheme == .dark ? 0 : 1
                )
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(appleUICardBorder(colorScheme), lineWidth: 1)
        )
    }

    @ViewBuilder
    private func dashedGridlines(count: Int, color: Color) -> some View {
        GeometryReader { geo in
            let w = geo.size.width
            let h = geo.size.height
            Path { path in
                guard count >= 2 else { return }
                for index in 0..<count {
                    let y = h * CGFloat(index) / CGFloat(count - 1)
                    path.move(to: CGPoint(x: 0, y: y))
                    path.addLine(to: CGPoint(x: w, y: y))
                }
            }
            .stroke(color, style: StrokeStyle(lineWidth: 0.75, dash: [3, 3]))
        }
    }

    @ViewBuilder
    private func barChart(secondaryForeground: Color) -> some View {
        let maxValue = max(series.map { max($0.value, 0) }.max() ?? 0, 1e-9)
        let gridColor = colorScheme == .dark ? Color.white.opacity(0.10) : Color.black.opacity(0.085)

        VStack(alignment: .leading, spacing: 8) {
            GeometryReader { geo in
                let labelFooterHeight: CGFloat = 22
                let valueHeaderHeight: CGFloat = 20
                let barPlotHeight = max(geo.size.height - labelFooterHeight - valueHeaderHeight, 40)
                ZStack(alignment: .bottom) {
                    dashedGridlines(count: 3, color: gridColor)
                        .frame(height: barPlotHeight)
                        .padding(.bottom, labelFooterHeight)

                    HStack(alignment: .bottom, spacing: 10) {
                        ForEach(Array(series.enumerated()), id: \.element.id) { idx, datum in
                            let ratio = max(datum.value, 0) / maxValue
                            let barHeight = max(CGFloat(ratio) * barPlotHeight, datum.value > 0 ? 4 : 0)
                            let barColor = appleUIParseColor(datum.colorSpec, fallbackIndex: idx, colorScheme: colorScheme)
                            VStack(spacing: 4) {
                                Text(appleUIFormatMetricNumber(datum.value, unit: unit))
                                    .font(.caption2.monospacedDigit())
                                    .foregroundStyle(secondaryForeground)
                                    .lineLimit(1)
                                    .minimumScaleFactor(0.75)
                                    .padding(.horizontal, 2)
                                    .background(Color("NolaSurfaceRaised").opacity(0.88))
                                    .frame(height: 16)
                                UnevenRoundedRectangle(
                                    topLeadingRadius: 6,
                                    bottomLeadingRadius: 2,
                                    bottomTrailingRadius: 2,
                                    topTrailingRadius: 6,
                                    style: .continuous
                                )
                                .fill(
                                    LinearGradient(
                                        colors: [barColor, barColor.opacity(0.78)],
                                        startPoint: .top,
                                        endPoint: .bottom
                                    )
                                )
                                .frame(height: barHeight)
                                Text(datum.label)
                                    .font(.caption2)
                                    .foregroundStyle(secondaryForeground)
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                                    .frame(height: 18)
                            }
                            .frame(maxWidth: .infinity)
                        }
                    }
                }
            }
            .frame(height: 182)
        }
    }

    private func smoothLinePath(points: [CGPoint]) -> Path {
        var path = Path()
        guard let first = points.first else { return path }
        path.move(to: first)
        guard points.count > 1 else { return path }
        for index in 1..<points.count {
            let prev = points[index - 1]
            let curr = points[index]
            let midX = (prev.x + curr.x) / 2
            path.addCurve(
                to: curr,
                control1: CGPoint(x: midX, y: prev.y),
                control2: CGPoint(x: midX, y: curr.y)
            )
        }
        return path
    }

    @ViewBuilder
    private func lineChart(secondaryForeground: Color) -> some View {
        let values = series.map(\.value)
        let minVal = min(values.min() ?? 0, 0)
        let maxVal = max(values.max() ?? 1, minVal + 1e-9)
        let span = max(maxVal - minVal, 1e-9)
        let strokeColor = appleUIParseColor(series.first?.colorSpec, fallbackIndex: 0, colorScheme: colorScheme)
        let gridColor = colorScheme == .dark ? Color.white.opacity(0.10) : Color.black.opacity(0.085)

        VStack(alignment: .leading, spacing: 6) {
            GeometryReader { geo in
                let width = max(geo.size.width, 1)
                let height = max(geo.size.height, 1)
                let insetX: CGFloat = 10
                let insetY: CGFloat = 10
                let usableW = max(width - insetX * 2, 1)
                let usableH = max(height - insetY * 2, 1)

                let points: [CGPoint] = series.enumerated().map { idx, datum in
                    let x: CGFloat
                    if series.count <= 1 {
                        x = width / 2
                    } else {
                        x = insetX + usableW * CGFloat(idx) / CGFloat(series.count - 1)
                    }
                    let normY = (datum.value - minVal) / span
                    let y = insetY + usableH * (1 - CGFloat(normY))
                    return CGPoint(x: x, y: y)
                }

                ZStack {
                    dashedGridlines(count: 3, color: gridColor)
                        .padding(.vertical, insetY)

                    if points.count >= 2 {
                        let curve = smoothLinePath(points: points)
                        Path { area in
                            area.addPath(curve)
                            if let last = points.last, let first = points.first {
                                area.addLine(to: CGPoint(x: last.x, y: height - insetY))
                                area.addLine(to: CGPoint(x: first.x, y: height - insetY))
                                area.closeSubpath()
                            }
                        }
                        .fill(
                            LinearGradient(
                                colors: [strokeColor.opacity(0.16), .clear],
                                startPoint: .top,
                                endPoint: .bottom
                            )
                        )

                        curve
                            .stroke(strokeColor, style: StrokeStyle(lineWidth: 2.25, lineCap: .round, lineJoin: .round))
                    }

                    ForEach(Array(points.enumerated()), id: \.offset) { idx, pt in
                        let dotColor = appleUIParseColor(series[idx].colorSpec, fallbackIndex: 0, colorScheme: colorScheme)
                        Circle()
                            .fill(Color("NolaSurfaceRaised"))
                            .frame(width: 8, height: 8)
                            .overlay(Circle().strokeBorder(dotColor, lineWidth: 2))
                            .position(pt)
                    }
                }
            }
            .frame(height: 156)

            HStack {
                ForEach(Array(series.enumerated()), id: \.element.id) { idx, datum in
                    if series.count <= 6 || idx == 0 || idx == series.count - 1 || idx == series.count / 2 {
                        Text(datum.label)
                            .font(.caption2)
                            .foregroundStyle(secondaryForeground)
                            .lineLimit(1)
                        if idx < series.count - 1 {
                            Spacer(minLength: 4)
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func pieChart(isDonut: Bool, primaryForeground: Color, secondaryForeground: Color) -> some View {
        let positiveItems = series.enumerated().filter { $0.element.value > 0 }
        let total = positiveItems.reduce(0.0) { $0 + $1.element.value }

        if total <= 0 {
            AppleUIInlineErrorCaption(message: String(localized: "a2ui.chart.noPositiveValues", defaultValue: "Chart has no positive values to display."))
        } else {
            let slices: [(index: Int, start: Angle, end: Angle, color: Color)] = {
                var running = -90.0
                return positiveItems.map { pair in
                    let degrees = (pair.element.value / total) * 360.0
                    let start = Angle.degrees(running)
                    running += degrees
                    let end = Angle.degrees(running)
                    let color = appleUIParseColor(pair.element.colorSpec, fallbackIndex: pair.offset, colorScheme: colorScheme)
                    return (pair.offset, start, end, color)
                }
            }()

            HStack {
                Spacer(minLength: 0)
                ZStack {
                    ForEach(slices, id: \.index) { slice in
                        AppleUIPieSliceShape(startAngle: slice.start, endAngle: slice.end)
                            .fill(slice.color)
                            .overlay(
                                AppleUIPieSliceShape(startAngle: slice.start, endAngle: slice.end)
                                    .stroke(Color("NolaSurfaceRaised"), lineWidth: 2)
                            )
                    }
                    if isDonut {
                        Circle()
                            .fill(Color("NolaSurfaceRaised"))
                            .frame(width: 94, height: 94)
                        VStack(spacing: 2) {
                            Text(appleUIFormatMetricNumber(total, unit: unit))
                                .font(.headline.weight(.semibold).monospacedDigit())
                                .tracking(-0.3)
                                .foregroundStyle(primaryForeground)
                                .lineLimit(1)
                                .minimumScaleFactor(0.65)
                            Text(String(localized: "a2ui.chart.total", defaultValue: "Total"))
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(secondaryForeground)
                        }
                        .frame(width: 82)
                    }
                }
                .frame(width: 158, height: 158)
                Spacer(minLength: 0)
            }
        }
    }

    @ViewBuilder
    private func legendView(primaryForeground: Color, secondaryForeground: Color) -> some View {
        let total = series.reduce(0.0) { $0 + max($1.value, 0) }
        let isCircular = normalizedType == "pie" || normalizedType == "donut"
        let columns = [GridItem(.adaptive(minimum: 148), spacing: 14, alignment: .leading)]

        LazyVGrid(columns: columns, alignment: .leading, spacing: 7) {
            ForEach(Array(series.enumerated()), id: \.element.id) { idx, datum in
                let swatch = appleUIParseColor(datum.colorSpec, fallbackIndex: idx, colorScheme: colorScheme)
                HStack(spacing: 5) {
                    Circle()
                        .fill(swatch)
                        .frame(width: 8, height: 8)
                    Text(datum.label)
                        .font(.caption)
                        .foregroundStyle(primaryForeground)
                        .lineLimit(1)
                    Spacer(minLength: 2)
                    if isCircular && total > 0 && datum.value >= 0 {
                        let pct = Int(((datum.value / total) * 100).rounded())
                        Text("\(appleUIFormatMetricNumber(datum.value, unit: unit)) (\(pct)%)")
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(secondaryForeground)
                            .lineLimit(1)
                    } else {
                        Text(appleUIFormatMetricNumber(datum.value, unit: unit))
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(secondaryForeground)
                            .lineLimit(1)
                    }
                }
            }
        }
    }
}

// MARK: - 3. Metric Primitive

private struct AppleUIMetricView: View {
    let label: String
    let value: String
    let delta: String?
    let trend: String
    let caption: String?
    @Environment(\.colorScheme) private var colorScheme

    private var trendStyle: (icon: String, colors: AppleUISemanticToneColors) {
        switch trend.lowercased() {
        case "up":
            return ("arrow.up.right", appleUISemanticToneColors(tone: "success", colorScheme: colorScheme))
        case "down":
            return ("arrow.down.right", appleUISemanticToneColors(tone: "danger", colorScheme: colorScheme))
        default:
            return ("minus", appleUISemanticToneColors(tone: "neutral", colorScheme: colorScheme))
        }
    }

    var body: some View {
        let primaryForeground = colorScheme == .dark ? Color.white : Color.primary
        let secondaryForeground = colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary

        VStack(alignment: .leading, spacing: 6) {
            if !label.isEmpty {
                Text(label)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(secondaryForeground)
            }

            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(value)
                    .font(.title2.weight(.semibold).monospacedDigit())
                    .tracking(-0.4)
                    .foregroundStyle(primaryForeground)
                    .textSelection(.enabled)

                if let delta, !delta.isEmpty {
                    let style = trendStyle
                    HStack(spacing: 3) {
                        Image(systemName: style.icon)
                            .font(.caption2.weight(.bold))
                        Text(delta)
                            .font(.caption.weight(.semibold).monospacedDigit())
                    }
                    .foregroundStyle(style.colors.foreground)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(style.colors.background, in: Capsule())
                    .overlay(Capsule().strokeBorder(style.colors.border, lineWidth: 0.75))
                }
            }

            if let caption, !caption.isEmpty {
                Text(caption)
                    .font(.caption)
                    .foregroundStyle(secondaryForeground)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(Color("NolaSurfaceRaised"))
                .shadow(
                    color: appleUICardShadow(colorScheme),
                    radius: colorScheme == .dark ? 0 : 3,
                    x: 0,
                    y: colorScheme == .dark ? 0 : 1
                )
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(appleUICardBorder(colorScheme), lineWidth: 1)
        )
    }
}

// MARK: - 4. Badge Primitive

private struct AppleUIBadgeView: View {
    let text: String
    let tone: String
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let toneColors = appleUISemanticToneColors(tone: tone, colorScheme: colorScheme)

        Text(text)
            .font(.caption.weight(.medium))
            .foregroundStyle(toneColors.foreground)
            .padding(.horizontal, 9)
            .padding(.vertical, 3)
            .background(toneColors.background, in: Capsule())
            .overlay(Capsule().strokeBorder(toneColors.border, lineWidth: 0.75))
    }
}

// MARK: - 5. Progress Primitive

private struct AppleUIProgressView: View {
    let value: Double
    let maxValue: Double
    let label: String?
    let showPercent: Bool
    let tone: String
    @Environment(\.colorScheme) private var colorScheme

    private var fraction: Double {
        guard maxValue > 0 else { return 0 }
        return min(max(value / maxValue, 0), 1)
    }

    var body: some View {
        let primaryForeground = colorScheme == .dark ? Color.white : Color.primary
        let secondaryForeground = colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary
        let toneColors = appleUISemanticToneColors(tone: tone, colorScheme: colorScheme)
        let trackFill = colorScheme == .dark ? Color.white.opacity(0.09) : Color.black.opacity(0.065)

        VStack(alignment: .leading, spacing: 6) {
            if (label?.isEmpty == false) || showPercent {
                HStack(spacing: 8) {
                    if let label, !label.isEmpty {
                        Text(label)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(primaryForeground)
                    }
                    Spacer(minLength: 4)
                    if showPercent {
                        Text("\(Int((fraction * 100).rounded()))%")
                            .font(.caption.weight(.semibold).monospacedDigit())
                            .foregroundStyle(secondaryForeground)
                    }
                }
            }

            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(trackFill)
                    Capsule()
                        .fill(
                            LinearGradient(
                                colors: [toneColors.solid, toneColors.gradientEnd],
                                startPoint: .leading,
                                endPoint: .trailing
                            )
                        )
                        .frame(width: max(0, geo.size.width * CGFloat(fraction)))
                        .animation(.easeInOut(duration: 0.25), value: fraction)
                }
            }
            .frame(height: 7)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(label ?? String(localized: "a2ui.progress", defaultValue: "Progress"))
            .accessibilityValue("\(Int((fraction * 100).rounded()))%")
        }
    }
}

// MARK: - 6. Accordion Primitive

private struct AppleUIAccordionView<Content: View>: View {
    let title: String
    let subtitle: String?
    let fontScale: CGFloat
    let content: () -> Content

    @State private var isExpanded: Bool
    @Environment(\.colorScheme) private var colorScheme

    init(
        title: String,
        subtitle: String?,
        defaultExpanded: Bool,
        fontScale: CGFloat = 1,
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.title = title
        self.subtitle = subtitle
        self.fontScale = fontScale
        self.content = content
        _isExpanded = State(initialValue: defaultExpanded)
    }

    var body: some View {
        let primaryForeground = colorScheme == .dark ? Color.white : Color.primary
        let secondaryForeground = colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary
        let hairline = appleUICardBorder(colorScheme)

        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.easeInOut(duration: 0.18)) {
                    isExpanded.toggle()
                }
            } label: {
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(title)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(primaryForeground)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        if let subtitle, !subtitle.isEmpty {
                            Text(subtitle)
                                .font(.system(size: 12.5 * fontScale))
                                .lineSpacing(3.5)
                                .foregroundStyle(secondaryForeground)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }

                    Image(systemName: "chevron.down")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(secondaryForeground)
                        .rotationEffect(.degrees(isExpanded ? 180 : 0))
                        .animation(.easeInOut(duration: 0.18), value: isExpanded)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 11)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isExpanded {
                Rectangle()
                    .fill(hairline)
                    .frame(height: 1)
                content()
                    .lineSpacing(3.5)
                    .padding(14)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(Color("NolaSurfaceRaised"))
                .shadow(
                    color: appleUICardShadow(colorScheme),
                    radius: colorScheme == .dark ? 0 : 3,
                    x: 0,
                    y: colorScheme == .dark ? 0 : 1
                )
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(hairline, lineWidth: 1)
        )
    }
}

// MARK: - 7. Callout Primitive

private struct AppleUICalloutView: View {
    let title: String?
    let text: String
    let tone: String
    var fontScale: CGFloat = 1
    @Environment(\.colorScheme) private var colorScheme

    private var iconName: String {
        switch tone.lowercased() {
        case "success":
            return "checkmark.circle.fill"
        case "warning":
            return "exclamationmark.triangle.fill"
        case "danger", "error":
            return "xmark.octagon.fill"
        default:
            return "info.circle.fill"
        }
    }

    var body: some View {
        let toneColors = appleUISemanticToneColors(tone: tone, colorScheme: colorScheme)
        let primaryForeground = colorScheme == .dark ? Color.white : Color.primary
        let bodyForeground = colorScheme == .dark ? Color.white.opacity(0.88) : Color.primary.opacity(0.88)
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)

        HStack(alignment: .top, spacing: 10) {
            Image(systemName: iconName)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(toneColors.solid)
                .padding(.top, 1)

            VStack(alignment: .leading, spacing: 4) {
                if let title, !title.isEmpty {
                    Text(title)
                        .font(.system(size: 14 * fontScale, weight: .semibold))
                        .foregroundStyle(primaryForeground)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if !text.isEmpty {
                    appleUIMarkdownText(text)
                        .font(.system(size: 13.5 * fontScale))
                        .lineSpacing(4)
                        .foregroundStyle(bodyForeground)
                        .tint(toneColors.solid)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, 16)
        .padding(.trailing, 14)
        .padding(.vertical, 12)
        .background(toneColors.background, in: shape)
        .overlay(alignment: .leading) {
            Capsule()
                .fill(toneColors.solid)
                .frame(width: 3)
                .padding(.vertical, 10)
                .padding(.leading, 4)
        }
        .overlay(
            shape.strokeBorder(toneColors.border, lineWidth: 1)
        )
    }
}

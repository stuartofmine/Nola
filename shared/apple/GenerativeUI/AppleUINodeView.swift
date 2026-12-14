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
    var onTextFocusChanged: (String, Bool) -> Void = { _, _ in }
    @State private var selectedTab = 0
    @State private var numericDraft: String?
    @FocusState private var textFocused: Bool

    var body: some View {
        if depth <= 32, let node = snapshot.nodes[id] {
            VStack(alignment: .leading, spacing: 6) {
                component(node)
                ForEach(Array(node.validation_errors.enumerated()), id: \.offset) { _, message in
                    Label(message, systemImage: "exclamationmark.circle")
                        .font(.caption).foregroundStyle(.red)
                }
            }
            .disabled(snapshot.phase != .ready || scalar(node.props["disabled"], as: Bool.self) == true)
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
            if presentationOnly {
                Text(node.props["text"]?.journalString ?? "")
                    .font(textFont(node.props["variant"]?.journalString))
            } else {
                Text(node.props["text"]?.journalString ?? "")
                    .font(textFont(node.props["variant"]?.journalString))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        case "Icon":
            AppleUIIconView(name: node.props["name"]?.journalString,
                svgPath: node.props["name"]?.journalObject?["svgPath"]?.journalString,
                label: node.props["ariaLabel"]?.journalString ?? node.props["name"]?.journalString ?? String(localized: "Icon"))
        case "Row", "Column", "List":
            AppleUIAxisLayout(horizontal: node.component == "Row" || (node.component == "List" && node.props["direction"]?.journalString == "horizontal"),
                justify: node.props["justify"]?.journalString ?? "start",
                align: node.props["align"]?.journalString ?? "stretch") {
                children(node, "children", weighted: node.component != "List")
            }
        case "Card":
            children(node, "child").padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color("NolaSurfaceRaised"), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Color("NolaDivider"), lineWidth: 1))
        case "Divider": Divider()
        case "Button":
            if presentationOnly {
                children(node, "child", presentationOnly: true)
            } else {
                let variant = node.props["variant"]?.journalString ?? "default"
                Button {
                    if let action = node.actions["action"] { dispatch(action) }
                } label: {
                    children(node, "child", presentationOnly: true)
                        .allowsHitTesting(false)
                        .frame(maxWidth: .infinity, minHeight: controlHeight)
                }
                .buttonStyle(AppleUIButtonStyle(variant: variant))
                .accessibilityIdentifier("a2ui.action.\(node.component_id)")
                .disabled(actionsDisabled || node.actions["action"] == nil || !node.validation_errors.isEmpty)
            }
        case "TextField":
            let labelText = label(node)
            let placeholder = node.props["placeholder"]?.journalString ?? ""
            let isLongText = node.props["variant"]?.journalString == "longText"
            VStack(alignment: .leading, spacing: 6) {
                if !labelText.isEmpty {
                    Text(labelText)
                        .contentShape(Rectangle())
                        .onTapGesture { textFocused = true }
                }
                if node.props["variant"]?.journalString == "obscured" {
                    SecureField(placeholder, text: binding(node, default: "")).focused($textFocused)
                        .modifier(AppleUITextFieldSurface())
                        .accessibilityIdentifier("a2ui.field.\(node.component_id)")
                } else if node.props["variant"]?.journalString == "number" {
                    TextField(placeholder, text: numericBinding(node))
                        .modifier(AppleUINumericInput(enabled: true))
                        .modifier(AppleUITextFieldSurface())
                        .focused($textFocused)
                        .accessibilityIdentifier("a2ui.field.\(node.component_id)")
                } else if isLongText {
                    TextField(placeholder, text: binding(node, default: ""), axis: .vertical)
                        .lineLimit(3...6)
                        .modifier(AppleUINumericInput(enabled: false))
                        .modifier(AppleUITextFieldSurface())
                        .focused($textFocused)
                        .accessibilityIdentifier("a2ui.field.\(node.component_id)")
                } else {
                    TextField(placeholder, text: binding(node, default: ""), axis: .horizontal)
                        .modifier(AppleUINumericInput(enabled: false))
                        .modifier(AppleUITextFieldSurface())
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
            Toggle(label(node), isOn: binding(node, default: false))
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
                VStack(alignment: .leading) {
                    HStack {
                        Text(label(node))
                        Spacer()
                        Text(formattedValue)
                            .font(.subheadline.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                    if step.isFinite, step > 0 {
                        Slider(value: binding(node, default: minimum), in: minimum...maximum, step: step)
                    } else {
                        Slider(value: binding(node, default: minimum), in: minimum...maximum)
                    }
                }.accessibilityLabel(label(node)).frame(minHeight: controlHeight)
                    .disabled(node.bindings["value"] == nil)
            }
        case "ChoicePicker":
            let labelText = label(node)
            VStack(alignment: .leading, spacing: 8) {
                if !labelText.isEmpty {
                    Text(labelText)
                }
                ForEach(Array((node.props["options"]?.journalArray ?? []).enumerated()), id: \.offset) { _, option in
                    if let fields = option.journalObject, let optionValue = fields["value"] {
                        let selected = value(id, "value", node.props["value"])?.journalArray ?? []
                        let isSelected = selected.contains(optionValue)
                        Button {
                            var next = node.props["variant"]?.journalString == "multipleSelection" ? selected : []
                            if let index = next.firstIndex(of: optionValue) { next.remove(at: index) }
                            else { next.append(optionValue) }
                            if let encoded = encode(next) { edit(id, "value", encoded) }
                        } label: {
                            HStack(spacing: 10) {
                                Text(fields["label"]?.journalString ?? "")
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                                    .foregroundStyle(isSelected ? Color("AccentColor") : .secondary)
                            }
                            .frame(minHeight: controlHeight)
                        }
                        .buttonStyle(AppleUIChoiceOptionButtonStyle(isSelected: isSelected))
                        .accessibilityAddTraits(isSelected ? .isSelected : [])
                        .disabled(node.bindings["value"] == nil)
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
        default:
            Text("\(String(localized: "a2ui.component.unsupported", defaultValue: "Component unavailable:")) \(node.component)")
                .foregroundStyle(.secondary)
        }
        }
    }

    private func children(_ node: AppleUINode<JSON>, _ slot: String, presentationOnly labelOnly: Bool = false, weighted: Bool = false) -> some View {
        ForEach(node.slots[slot] ?? [], id: \.self) { child in
            // Type erasure breaks the recursive opaque View type, not identity.
            AnyView(AppleUINodeView(id: child, snapshot: snapshot, value: value,
                edit: edit, dispatch: dispatch, present: present, depth: depth + 1, presentationOnly: presentationOnly || labelOnly, actionsDisabled: actionsDisabled, onTextFocusChanged: onTextFocusChanged))
                .layoutValue(key: AppleUIChildWeight.self, value: weighted ? CGFloat(scalar(snapshot.nodes[child]?.props["weight"], as: Double.self) ?? 0) : 0)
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
        guard let value, let data = try? JSONEncoder().encode(value) else { return nil }
        return try? JSONDecoder().decode(type, from: data)
    }
    private func label(_ node: AppleUINode<JSON>) -> String {
        node.props["label"]?.journalString ?? node.props["ariaLabel"]?.journalString ?? ""
    }
    private func textFont(_ variant: String?) -> Font {
        switch variant {
        case "h1": .title
        case "h2": .title2
        case "h3": .title3
        case "h4", "h5", "h6": .headline
        case "caption": .caption
        default: .body
        }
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
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        AppleUIButtonBody(
            label: configuration.label,
            variant: variant,
            isPressed: configuration.isPressed,
            isEnabled: isEnabled
        )
    }
}

private struct AppleUIButtonBody<Label: View>: View {
    let label: Label
    let variant: String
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
            .font(.subheadline.weight((variant == "primary" || isDestructive) ? .semibold : .medium))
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

    private var fillColor: Color {
        if isSelected {
            if isEnabled && isPressed {
                return Color("AccentColor").opacity(colorScheme == .dark ? 0.24 : 0.16)
            }
            if isEnabled && isHovered {
                return Color("AccentColor").opacity(colorScheme == .dark ? 0.19 : 0.13)
            }
            return Color("AccentColor").opacity(colorScheme == .dark ? 0.15 : 0.10)
        }
        if colorScheme == .dark {
            if isEnabled && isPressed { return Color.primary.opacity(0.12) }
            if isEnabled && isHovered { return Color.primary.opacity(0.08) }
            return Color.primary.opacity(0.04)
        }
        if isEnabled && isPressed { return Color.black.opacity(0.08) }
        if isEnabled && isHovered { return Color.black.opacity(0.05) }
        return Color.black.opacity(0.025)
    }

    private var borderColor: Color {
        if isSelected {
            return Color("AccentColor")
        }
        return Color("NolaDivider")
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        label
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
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
    @ViewBuilder func body(content: Content) -> some View {
        #if os(iOS)
        content
            .textFieldStyle(.plain)
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .stroke(DesignTokens.borderColor, lineWidth: 1)
            )
        #else
        content.textFieldStyle(.roundedBorder)
        #endif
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

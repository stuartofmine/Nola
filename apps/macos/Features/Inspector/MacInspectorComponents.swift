// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Provides reusable presentation primitives for macOS conversation inspector modules.

import AppKit
import SwiftUI

struct MacInspectorSection<Content: View>: View {
    let title: String
    let showsDivider: Bool
    let showsTitle: Bool
    private let content: Content

    init(
        title: String,
        showsDivider: Bool = true,
        showsTitle: Bool = true,
        @ViewBuilder content: () -> Content
    ) {
        self.title = title
        self.showsDivider = showsDivider
        self.showsTitle = showsTitle
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            if showsTitle {
                Text(title)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(.primary)
                    .padding(.horizontal, 2)
                    .accessibilityAddTraits(.isHeader)
            }

            VStack(alignment: .leading, spacing: 6) {
                content
            }
            .padding(.horizontal, 2)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 2)
        .padding(.bottom, showsDivider ? 10 : 0)
        .overlay(alignment: .bottom) {
            if showsDivider {
                Rectangle()
                    .fill(MacDesignColor.borderSubtle.opacity(0.7))
                    .frame(height: 0.5)
            }
        }
    }
}

struct MacInspectorDocumentEditor: View {
        @Binding var text: String
        let placeholder: String
        let minHeight: CGFloat
        var fontSize: CGFloat = MacDesignTokens.Typography.inspectorBody
        var isMonospaced: Bool = false
        var isEditable: Bool = true
        var fillsHeight: Bool = false
        var showsChrome: Bool = true
        var onFocusChange: ((Bool) -> Void)? = nil
        @State private var isFocused = false
        @Environment(\.colorScheme) private var colorScheme

        private var borderColor: Color {
            if colorScheme == .dark {
                return isFocused ? Color.white.opacity(0.24) : Color.white.opacity(0.09)
            }
            return isFocused ? MacDesignColor.controlOutline : MacDesignColor.borderSubtle
        }

        var body: some View {
            MacInspectorTextKit1Editor(
                text: $text,
                placeholder: placeholder,
                fontSize: fontSize,
                isMonospaced: isMonospaced,
                isEditable: isEditable,
                colorScheme: colorScheme,
                onFocusChange: { focused in
                    if isFocused != focused {
                        isFocused = focused
                    }
                    onFocusChange?(focused)
                }
            )
            .frame(
                maxWidth: .infinity,
                minHeight: minHeight,
                maxHeight: fillsHeight ? .infinity : minHeight
            )
            .background(
                MacDesignColor.panel,
                in: RoundedRectangle(cornerRadius: showsChrome ? MacDesignTokens.Radius.card : 0, style: .continuous)
            )
            .overlay {
                if showsChrome {
                    RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                        .strokeBorder(isFocused ? borderColor : MacDesignColor.glassRim, lineWidth: 1)
                }
            }
            .animation(.easeOut(duration: MacDesignTokens.Motion.selection), value: isFocused)
        }
    }

/// Custom `NSTextView` drawing its placeholder directly at `textContainerOrigin`
/// so placeholder hides instantaneously on any keystroke or CJK/IME marked text
/// and aligns pixel-for-pixel with typed text.
private final class MacInspectorTextView: NSTextView {
    var placeholderString: String = "" {
        didSet {
            if oldValue != placeholderString {
                needsDisplay = true
            }
        }
    }

    override func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        super.setMarkedText(string, selectedRange: selectedRange, replacementRange: replacementRange)
        needsDisplay = true
    }

    override func unmarkText() {
        super.unmarkText()
        needsDisplay = true
    }

    override func didChangeText() {
        super.didChangeText()
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard string.isEmpty, !hasMarkedText(), !placeholderString.isEmpty else { return }
        let origin = textContainerOrigin
        let padding = textContainer?.lineFragmentPadding ?? 0
        let drawWidth = max(40, bounds.width - (origin.x + padding) * 2)
        let drawRect = NSRect(
            x: origin.x + padding,
            y: origin.y,
            width: drawWidth,
            height: max(20, bounds.height - origin.y * 2)
        )
        let attrs: [NSAttributedString.Key: Any] = [
            .font: font ?? NSFont.systemFont(ofSize: NSFont.systemFontSize),
            .foregroundColor: NSColor.secondaryLabelColor,
            .paragraphStyle: (typingAttributes[.paragraphStyle] as? NSParagraphStyle) ?? NSParagraphStyle.default,
        ]
        (placeholderString as NSString).draw(
            with: drawRect,
            options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine],
            attributes: attrs
        )
    }
}

private final class MacInspectorEditorScrollView: NSScrollView {
    override func layout() {
        super.layout()
        guard let textView = documentView as? NSTextView else { return }
        let targetWidth = max(120, contentSize.width)
        let targetMinHeight = max(40, contentSize.height)
        if abs(textView.minSize.height - targetMinHeight) > 0.5 {
            textView.minSize = NSSize(width: 0, height: targetMinHeight)
        }
        if abs(textView.frame.width - targetWidth) > 0.5 {
            textView.setFrameSize(NSSize(width: targetWidth, height: max(targetMinHeight, textView.frame.height)))
            if let textContainer = textView.textContainer {
                let containerWidth = max(80, targetWidth - textView.textContainerInset.width * 2)
                textContainer.containerSize = NSSize(width: containerWidth, height: CGFloat.greatestFiniteMagnitude)
                textView.layoutManager?.ensureLayout(for: textContainer)
            }
        }
    }
}

/// Explicit TextKit 1 `NSTextView` wrapper for inspector and settings markdown editors.
/// Avoids macOS 15+ SwiftUI `TextEditor` TextKit 2 fallback jumps and protects
/// active CJK/IME composition (`hasMarkedText()`) from being overwritten mid-input.
private struct MacInspectorTextKit1Editor: NSViewRepresentable {
    @Binding var text: String
    let placeholder: String
    let fontSize: CGFloat
    let isMonospaced: Bool
    let isEditable: Bool
    let colorScheme: ColorScheme
    let onFocusChange: (Bool) -> Void

    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: MacInspectorTextKit1Editor
        var isPushingUserEdit = false
        weak var textView: MacInspectorTextView?

        init(parent: MacInspectorTextKit1Editor) {
            self.parent = parent
        }

        func textDidBeginEditing(_ notification: Notification) {
            parent.onFocusChange(true)
        }

        func textDidEndEditing(_ notification: Notification) {
            if let textView, !textView.hasMarkedText() {
                let current = textView.string
                if parent.text != current {
                    isPushingUserEdit = true
                    parent.text = current
                    isPushingUserEdit = false
                }
            }
            parent.onFocusChange(false)
        }

        func textDidChange(_ notification: Notification) {
            guard let textView = notification.object as? MacInspectorTextView else { return }
            textView.needsDisplay = true
            // Never push intermediate CJK/IME marked text back through SwiftUI
            // bindings; wait until composition commits or regular characters change.
            if textView.hasMarkedText() { return }
            let updated = textView.string
            guard parent.text != updated else { return }
            isPushingUserEdit = true
            parent.text = updated
            isPushingUserEdit = false
        }
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(parent: self)
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = MacInspectorEditorScrollView()
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.borderType = .noBorder
        scrollView.drawsBackground = false
        scrollView.contentView.drawsBackground = false
        scrollView.automaticallyAdjustsContentInsets = false
        scrollView.contentInsets = NSEdgeInsetsZero
        scrollView.scrollerInsets = NSEdgeInsetsZero

        // Explicit TextKit 1 stack up front (never trigger TextKit 2 -> 1 fallback).
        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        layoutManager.allowsNonContiguousLayout = false
        textStorage.addLayoutManager(layoutManager)
        let textContainer = NSTextContainer(size: NSSize(width: 240, height: CGFloat.greatestFiniteMagnitude))
        textContainer.widthTracksTextView = true
        textContainer.lineFragmentPadding = 2
        layoutManager.addTextContainer(textContainer)

        let textView = MacInspectorTextView(frame: NSRect(x: 0, y: 0, width: 240, height: 150), textContainer: textContainer)
        textView.autoresizingMask = [.width]
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.minSize = NSSize(width: 0, height: 120)
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        textView.isRichText = false
        textView.importsGraphics = false
        textView.allowsUndo = true
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.drawsBackground = false
        textView.textContainerInset = NSSize(width: 8, height: 8)
        textView.placeholderString = placeholder
        textView.delegate = context.coordinator
        textView.setAccessibilityLabel(placeholder)

        applyAppearance(to: textView)
        textView.string = text
        layoutManager.ensureLayout(for: textContainer)

        scrollView.documentView = textView
        context.coordinator.textView = textView
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        context.coordinator.parent = self
        scrollView.automaticallyAdjustsContentInsets = false
        scrollView.contentInsets = NSEdgeInsetsZero
        guard let textView = scrollView.documentView as? MacInspectorTextView else { return }
        textView.placeholderString = placeholder
        applyAppearance(to: textView)

        let targetWidth = max(120, scrollView.contentSize.width)
        let targetMinHeight = max(40, scrollView.contentSize.height)
        if abs(textView.minSize.height - targetMinHeight) > 0.5 {
            textView.minSize = NSSize(width: 0, height: targetMinHeight)
        }
        if let textContainer = textView.textContainer {
            let containerWidth = max(80, targetWidth - textView.textContainerInset.width * 2)
            if abs(textContainer.containerSize.width - containerWidth) > 1 {
                textContainer.containerSize = NSSize(width: containerWidth, height: CGFloat.greatestFiniteMagnitude)
                textView.layoutManager?.ensureLayout(for: textContainer)
            }
        }

        // Never overwrite while user is typing or composing IME marked text.
        guard !context.coordinator.isPushingUserEdit, !textView.hasMarkedText() else { return }
        if textView.string != text {
            let previousSelection = textView.selectedRange()
            textView.string = text
            let length = (text as NSString).length
            let clampedLocation = min(previousSelection.location, length)
            let clampedLength = min(previousSelection.length, max(0, length - clampedLocation))
            textView.setSelectedRange(NSRange(location: clampedLocation, length: clampedLength))
            if let textContainer = textView.textContainer {
                textView.layoutManager?.ensureLayout(for: textContainer)
            }
            textView.needsDisplay = true
        }
    }

    private func applyAppearance(to textView: NSTextView) {
        if textView.isEditable != isEditable {
            textView.isEditable = isEditable
        }
        // Never overwrite font/typingAttributes/markedTextAttributes while composing CJK/IME marked text.
        guard !textView.hasMarkedText() else { return }
        let font = isMonospaced
            ? NSFont.monospacedSystemFont(ofSize: fontSize, weight: .regular)
            : NSFont.systemFont(ofSize: fontSize)
        if textView.font == font && textView.textColor == .labelColor && textView.markedTextAttributes != nil {
            return
        }
        let textColor: NSColor = .labelColor
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = 2
        textView.font = font
        textView.textColor = textColor
        textView.insertionPointColor = textColor
        textView.typingAttributes = [
            .font: font,
            .foregroundColor: textColor,
            .paragraphStyle: paragraph,
        ]
        textView.markedTextAttributes = [
            .font: font,
            .foregroundColor: textColor,
            .underlineStyle: NSUnderlineStyle.single.rawValue,
            .underlineColor: NSColor.controlAccentColor,
            .backgroundColor: NSColor.controlAccentColor.withAlphaComponent(0.12),
        ]
    }
}

struct MacConversationRecallRow: View {
        let result: MacConversationRecallResult
        @State private var isExpanded = false

        private var sourceTitle: String {
            switch result.source {
            case .originalMessage:
                switch result.role {
                case .some(.user): return String(localized: "Your message", table: "Chat")
                case .some(.assistant): return String(localized: "Nola response", table: "Chat")
                default: return String(localized: "Conversation message", table: "Chat")
                }
            case .compactionSummary:
                return String(localized: "Compaction summary", table: "Chat")
            }
        }

        private var symbol: String {
            result.source == .compactionSummary ? "archivebox" : "text.bubble"
        }

        var body: some View {
            VStack(alignment: .leading, spacing: 6) {
                Button {
                    withAnimation(MacDesignTokens.Motion.disclosureAnimation) {
                        isExpanded.toggle()
                    }
                } label: {
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(spacing: 7) {
                            Image(systemName: symbol)
                                .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .semibold))
                                .foregroundStyle(result.source == .compactionSummary ? MacDesignColor.warning : Color.secondary)
                                .frame(width: 16)
                            Text(sourceTitle)
                                .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .semibold))
                            Spacer(minLength: 6)
                            Image(systemName: "chevron.down")
                                .font(.system(size: 10.5, weight: .semibold))
                                .foregroundStyle(.secondary)
                                .rotationEffect(.degrees(isExpanded ? 180 : 0))
                                .accessibilityHidden(true)
                        }

                        if !isExpanded {
                            Text(result.snippet)
                                .font(.system(size: MacDesignTokens.Typography.inspectorCaption))
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                                .lineSpacing(2)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(MacHorizontalBarButtonStyle(isSubtle: true, isExpanded: isExpanded))
                .accessibilityValue(isExpanded ? Text("Expanded", tableName: "Chat") : Text("Collapsed", tableName: "Chat"))

                if isExpanded {
                    Text(result.content)
                        .font(.system(size: MacDesignTokens.Typography.inspectorCaption))
                        .foregroundStyle(.secondary)
                        .lineLimit(18)
                        .lineSpacing(2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .textSelection(.enabled)
                        .padding(.horizontal, 8)
                        .padding(.bottom, 4)
                        .macDisclosureTransition()
                }
            }
        }
    }

struct MacInspectorToggleRow: View {
        let symbol: String
        let title: String
        let detail: String?
        @Binding var isOn: Bool
        @State private var isHovered = false
        @Environment(\.isEnabled) private var isEnabled

        init(
            symbol: String,
            title: String,
            detail: String? = nil,
            isOn: Binding<Bool>
        ) {
            self.symbol = symbol
            self.title = title
            self.detail = detail
            _isOn = isOn
        }

        var body: some View {
            Toggle(isOn: $isOn) {
                HStack(alignment: .top, spacing: 9) {
                    Image(systemName: symbol)
                        .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .semibold))
                        .frame(width: 26, height: 26)
                        .foregroundStyle(isOn ? MacDesignColor.brand : Color.secondary)
                        .background(
                            (isOn ? MacDesignColor.brand : Color.primary).opacity(isOn ? 0.085 : 0.035),
                            in: Circle()
                        )

                    VStack(alignment: .leading, spacing: MacDesignTokens.Spacing.xxs) {
                        Text(title)
                            .font(.system(size: MacDesignTokens.Typography.inspectorBody, weight: .medium))
                            .lineLimit(2)

                        if let detail {
                            Text(detail)
                                .font(.system(size: MacDesignTokens.Typography.inspectorCaption))
                                .foregroundStyle(.secondary)
                                .lineSpacing(1)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .toggleStyle(.macSwitch)
            .accessibilityLabel(Text(title))
            .padding(.horizontal, 8)
            .padding(.vertical, detail == nil ? 6 : 8)
            .frame(
                maxWidth: .infinity,
                minHeight: detail == nil ? 38 : 52,
                alignment: .leading
            )
            .background(
                isEnabled && isHovered ? Color.primary.opacity(0.055) : Color.clear,
                in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
            )
            .onHover { isHovered = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .contentShape(Rectangle())
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered)
            .animation(.easeOut(duration: MacDesignTokens.Motion.selection), value: isOn)
        }
    }

struct MacInspectorEmptyState: View {
    let symbol: String
    let message: String

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(.secondary)
                .frame(width: 28, height: 28)
                .background(Color.primary.opacity(0.055), in: Circle())
            Text(message)
                .font(.system(size: MacDesignTokens.Typography.inspectorBody))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
    }
}

struct MacInspectorRow: View {
        let symbol: String
        let title: String
        let value: String

        var body: some View {
            HStack(alignment: .center, spacing: 9) {
                Image(systemName: symbol)
                    .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .semibold))
                    .frame(width: 26, height: 26)
                    .foregroundStyle(.secondary)
                    .background(
                        Color.primary.opacity(0.04),
                        in: Circle()
                    )

                Text(title)
                    .font(.system(size: MacDesignTokens.Typography.inspectorBody, weight: .medium))
                    .foregroundStyle(.primary)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                    .help(title)

                Spacer(minLength: 8)

                Text(value)
                    .font(.system(size: MacDesignTokens.Typography.inspectorBody))
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(maxWidth: 132, alignment: .trailing)
                    .help(value)
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 5)
            .frame(maxWidth: .infinity, minHeight: 38)
            .contentShape(Rectangle())
        }
    }

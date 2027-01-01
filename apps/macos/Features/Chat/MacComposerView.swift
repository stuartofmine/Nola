// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Owns the native macOS chat composer, attachment input, and submission controls.

import AppKit
import SwiftUI
import UniformTypeIdentifiers

final class MacAttachmentPasteTextView: NSTextView {
    private let draftUndoManager = UndoManager()
    override var undoManager: UndoManager? { draftUndoManager }

    var submitsReturn = true
    var pastedText: ((String) -> Void)?
    var placeholder: String = "" { didSet { needsDisplay = true } }
    var resolvedTextColor: NSColor = .labelColor
    var resolvedPlaceholderColor: NSColor = .placeholderTextColor
    var attachmentPasteHandler: (() -> Bool)?
    var onPasteLongText: ((String) -> Void)?
    var attachmentDropHandler: ((NSPasteboard) -> Bool)?
    var submitHandler: (() -> Void)?
    var mentionHandler: ((String) -> Bool)?
    var focusChangeHandler: ((Bool) -> Void)?

    private static let lineHeightLayoutManager = NSLayoutManager()
    private var appliedReadingFont: AppleReadingFontPreference?
    private var appliedFontScale: CGFloat?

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
        typingAttributes[.foregroundColor] = resolvedTextColor
        if !hasMarkedText(), let storage = textStorage, storage.length > 0 {
            storage.addAttribute(.foregroundColor, value: resolvedTextColor, range: NSRange(location: 0, length: storage.length))
        }
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard string.isEmpty, !hasMarkedText(), !placeholder.isEmpty, let container = textContainer else { return }
        let style = (defaultParagraphStyle?.mutableCopy() as? NSMutableParagraphStyle) ?? NSMutableParagraphStyle()
        style.lineBreakMode = .byTruncatingTail
        let activeFont = font ?? NSFont.systemFont(ofSize: 16)
        let attrs: [NSAttributedString.Key: Any] = [.font: activeFont, .foregroundColor: resolvedPlaceholderColor, .paragraphStyle: style]
        let origin = textContainerOrigin
        let padding = container.lineFragmentPadding
        let drawWidth = max(0, container.containerSize.width - padding * 2)
        let lineHeight = Self.lineHeightLayoutManager.defaultLineHeight(for: activeFont)
        (placeholder as NSString).draw(
            with: NSRect(x: origin.x + padding, y: origin.y, width: drawWidth, height: lineHeight + 2),
            options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine], attributes: attrs
        )
    }

    private var appliedIsDark: Bool?

    func applyComposerColors(isDark: Bool) {
        let targetAppearanceName: NSAppearance.Name = isDark ? .darkAqua : .aqua
        if appliedIsDark == isDark && appearance?.name == targetAppearanceName {
            return
        }
        appliedIsDark = isDark
        usesAdaptiveColorMappingForDarkAppearance = false
        let fg = isDark ? NSColor(srgbRed: 0.96, green: 0.97, blue: 0.99, alpha: 1.0) : NSColor(srgbRed: 0.08, green: 0.09, blue: 0.12, alpha: 1.0)
        let ph = isDark ? NSColor(srgbRed: 0.96, green: 0.97, blue: 0.99, alpha: 0.45) : NSColor(srgbRed: 0.08, green: 0.09, blue: 0.12, alpha: 0.42)
        resolvedTextColor = fg
        resolvedPlaceholderColor = ph
        if appearance?.name != targetAppearanceName { appearance = NSAppearance(named: targetAppearanceName) }
        drawsBackground = false
        backgroundColor = .clear
        textColor = fg
        insertionPointColor = NSColor(named: "AccentColor") ?? fg
        typingAttributes[.foregroundColor] = fg
        var marked = markedTextAttributes ?? [:]
        marked[.foregroundColor] = fg
        markedTextAttributes = marked
        if !hasMarkedText(), let storage = textStorage, storage.length > 0 {
            storage.addAttribute(.foregroundColor, value: fg, range: NSRange(location: 0, length: storage.length))
        }
        needsDisplay = true
    }

    func configureComposerTypography(
        preference: AppleReadingFontPreference = .current,
        fontScale: CGFloat = AppleFontScalePreference.current.multiplier
    ) {
        let inputFont = preference.nsFont(size: 16 * fontScale)
        let fontChanged = appliedReadingFont != preference || appliedFontScale != fontScale || font != inputFont
        // Never mutate NSTextView typography/typingAttributes mid-IME composition or on no-op updateNSView ticks.
        guard fontChanged, !hasMarkedText() else { return }
        appliedReadingFont = preference
        appliedFontScale = fontScale
        font = inputFont
        textColor = resolvedTextColor
        let naturalLineHeight = Self.lineHeightLayoutManager.defaultLineHeight(for: inputFont)
        textContainerInset = NSSize(width: 0, height: max(5, (36 - naturalLineHeight) / 2))
        let paragraph = NSMutableParagraphStyle()
        defaultParagraphStyle = paragraph
        typingAttributes[.font] = inputFont
        typingAttributes[.foregroundColor] = resolvedTextColor
        typingAttributes[.paragraphStyle] = paragraph
        var marked = markedTextAttributes ?? [:]
        marked[.font] = inputFont
        markedTextAttributes = marked
        if let storage = textStorage, storage.length > 0 {
            storage.addAttribute(.font, value: inputFont, range: NSRange(location: 0, length: storage.length))
            if let container = textContainer { layoutManager?.ensureLayout(for: container) }
            needsDisplay = true
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        textColor = resolvedTextColor
        typingAttributes[.foregroundColor] = resolvedTextColor
        insertionPointColor = NSColor(named: "AccentColor") ?? resolvedTextColor
        needsDisplay = true
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { focusChangeHandler?(true) }
        return accepted
    }

    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        if accepted { focusChangeHandler?(false) }
        return accepted
    }

    override func paste(_ sender: Any?) {
        if attachmentPasteHandler?() == true { return }
        if let onPasteLongText, let pastedString = NSPasteboard.general.string(forType: .string),
           AppleLongPastePolicy.shouldConvertToFile(pastedString) {
            onPasteLongText(pastedString)
            return
        }
        super.paste(sender)
        pastedText?(string)
    }

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        canImportAttachments(from: sender.draggingPasteboard) ? .copy : super.draggingEntered(sender)
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        attachmentDropHandler?(sender.draggingPasteboard) == true ? true : super.performDragOperation(sender)
    }

    func canImportAttachments(from pasteboard: NSPasteboard) -> Bool {
        pasteboard.canReadObject(forClasses: [NSURL.self, NSImage.self], options: [.urlReadingFileURLsOnly: true])
            || pasteboard.availableType(from: [.png, .tiff]) != nil
    }

    override func keyDown(with event: NSEvent) {
        let isReturn = event.keyCode == 36 || event.keyCode == 76
        let editingModifiers = event.modifierFlags.intersection([.shift, .option, .control, .command])
        if isReturn, (editingModifiers.isEmpty || editingModifiers == .command), !hasMarkedText(), event.isARepeat { return }
        if editingModifiers.isEmpty, !hasMarkedText(),
           let command = [126: "up", 125: "down", 53: "dismiss", 48: "complete", 36: "accept", 76: "accept"][Int(event.keyCode)],
           mentionHandler?(command) == true { return }
        if isReturn, editingModifiers == .command, !hasMarkedText(), !event.isARepeat { submitHandler?(); return }
        if submitsReturn, MacAssistantPreferences.sendShortcut != "cmd_enter", isReturn, editingModifiers.isEmpty, !hasMarkedText() {
            submitHandler?(); return
        }
        super.keyDown(with: event)
    }
}

@MainActor
enum MacComposerTextMeasurement {
    private struct CacheKey: Equatable {
        let text: String
        let width, maxHeight, insetHeight, lineFragmentPadding, fontSize: CGFloat
        let fontName: String
    }

    private static let sharedStorage = NSTextStorage()
    private static let sharedContainer = NSTextContainer(size: NSSize(width: CGFloat(400), height: CGFloat.greatestFiniteMagnitude))
    private static let sharedManager: NSLayoutManager = {
        let manager = NSLayoutManager()
        manager.allowsNonContiguousLayout = false
        sharedStorage.addLayoutManager(manager)
        manager.addTextContainer(sharedContainer)
        return manager
    }()
    private static var lastKey: CacheKey?
    private static var lastSize: CGSize = .zero

    static func size(for textView: NSTextView, width: CGFloat, maxHeight: CGFloat = 132) -> CGSize {
        let padding = textView.textContainer?.lineFragmentPadding ?? 0
        let font = textView.font ?? NSFont.systemFont(ofSize: 16)
        let insets = textView.textContainerInset.height * 2
        let key = CacheKey(
            text: textView.string, width: width, maxHeight: maxHeight, insetHeight: insets,
            lineFragmentPadding: padding, fontSize: font.pointSize, fontName: font.fontName
        )
        if let lastKey, lastKey == key { return lastSize }
        let manager = sharedManager
        sharedContainer.containerSize = NSSize(width: width, height: .greatestFiniteMagnitude)
        sharedContainer.lineFragmentPadding = padding
        sharedStorage.setAttributedString(textView.attributedString())
        manager.ensureLayout(for: sharedContainer)
        let lineHeight = max(textView.defaultParagraphStyle?.minimumLineHeight ?? 0, manager.defaultLineHeight(for: font))
        let height = max(lineHeight, manager.usedRect(for: sharedContainer).height) + insets
        let measured = CGSize(width: width, height: min(maxHeight, max(30, height)))
        lastKey = key; lastSize = measured
        return measured
    }
}

private struct MacComposerEditorPlaceholderKey: EnvironmentKey { static let defaultValue: String? = nil }
private struct MacComposerEditorMaxHeightKey: EnvironmentKey { static let defaultValue: CGFloat? = nil }

extension EnvironmentValues {
    var macComposerEditorPlaceholder: String? {
        get { self[MacComposerEditorPlaceholderKey.self] }
        set { self[MacComposerEditorPlaceholderKey.self] = newValue }
    }
    var macComposerEditorMaxHeight: CGFloat? {
        get { self[MacComposerEditorMaxHeightKey.self] }
        set { self[MacComposerEditorMaxHeightKey.self] = newValue }
    }
}

private final class MacComposerScrollView: NSScrollView {
    override func layout() {
        super.layout()
        let contentSize = contentView.bounds.size
        guard contentSize.width.isFinite, contentSize.width > 0, contentSize.height.isFinite,
              let textView = documentView as? MacAttachmentPasteTextView else { return }
        let targetMinHeight = max(30, contentSize.height)
        if abs(textView.minSize.height - targetMinHeight) > 0.5 { textView.minSize = NSSize(width: 0, height: targetMinHeight) }
        var needsRelayout = false
        var frame = textView.frame
        if abs(frame.width - contentSize.width) > 0.5 { frame.size.width = contentSize.width; needsRelayout = true }
        if frame.height < targetMinHeight - 0.5 { frame.size.height = targetMinHeight; needsRelayout = true }
        if needsRelayout {
            textView.frame = frame
            textView.textContainer?.containerSize = NSSize(width: contentSize.width, height: CGFloat.greatestFiniteMagnitude)
            if let container = textView.textContainer { textView.layoutManager?.ensureLayout(for: container) }
            textView.needsDisplay = true
        }
    }

    override var acceptsFirstResponder: Bool {
        guard let textView = documentView as? MacAttachmentPasteTextView else { return false }
        return window?.firstResponder !== textView
    }

    override func becomeFirstResponder() -> Bool {
        if let textView = documentView as? MacAttachmentPasteTextView, let window, window.firstResponder === textView { return false }
        let accepted = super.becomeFirstResponder()
        if accepted {
            DispatchQueue.main.async { [weak self] in
                guard let self, let textView = self.documentView as? MacAttachmentPasteTextView,
                      self.window?.firstResponder === self else { return }
                self.window?.makeFirstResponder(textView)
            }
        }
        return accepted
    }
}

struct MacComposerTextEditor: NSViewRepresentable {
    @Binding var text: String
    let conversationID: String
    let focused: FocusState<Bool>.Binding
    var focusRequest: Int = 0
    let onPasteAttachments: () -> Bool
    var onPasteLongText: ((String) -> Void)? = nil
    let onDropAttachments: (NSPasteboard) -> Bool
    let onSubmit: () -> Void
    var submitsReturn = true
    var mentionCommand: (String) -> Bool = { _ in false }
    var mentionEditor = AppleMentionEditor()
    var editorAccessibilityIdentifier: String?
    var placeholder: String? = nil
    var maxHeight: CGFloat? = nil
    var isDarkOverride: Bool? = nil
    @Environment(\.macComposerEditorPlaceholder) private var environmentPlaceholder
    @Environment(\.macComposerEditorMaxHeight) private var environmentMaxHeight
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    private var readingFont: AppleReadingFontPreference { AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system }
    private var fontScale: CGFloat { (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier }
    private var resolvedPlaceholder: String { placeholder ?? environmentPlaceholder ?? String(localized: "Message Nola") }
    private var resolvedMaxHeight: CGFloat { maxHeight ?? environmentMaxHeight ?? 132 }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    private func bindHandlers(to textView: MacAttachmentPasteTextView, coordinator: Coordinator) {
        textView.attachmentPasteHandler = onPasteAttachments
        textView.onPasteLongText = onPasteLongText
        textView.attachmentDropHandler = onDropAttachments
        textView.submitsReturn = submitsReturn
        textView.submitHandler = onSubmit
        textView.mentionHandler = mentionCommand
        textView.pastedText = mentionEditor.pasted
        textView.focusChangeHandler = { [weak coordinator] in coordinator?.publishFocus($0) }
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = MacComposerScrollView()
        scrollView.drawsBackground = false; scrollView.backgroundColor = .clear; scrollView.contentView.drawsBackground = false
        scrollView.borderType = .noBorder; scrollView.hasHorizontalScroller = false; scrollView.hasVerticalScroller = true; scrollView.autohidesScrollers = true
        scrollView.automaticallyAdjustsContentInsets = false; scrollView.contentInsets = NSEdgeInsetsZero; scrollView.scrollerInsets = NSEdgeInsetsZero

        // Explicit TextKit 1 stack up front to avoid macOS 15+ TextKit 2 -> 1 fallback.
        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        layoutManager.allowsNonContiguousLayout = false
        let textContainer = NSTextContainer(size: NSSize(width: 400, height: CGFloat.greatestFiniteMagnitude))
        textContainer.lineFragmentPadding = 0
        textContainer.widthTracksTextView = true
        layoutManager.addTextContainer(textContainer)
        textStorage.addLayoutManager(layoutManager)

        let textView = MacAttachmentPasteTextView(frame: NSRect(x: 0, y: 0, width: 400, height: 36), textContainer: textContainer)
        if let editorAccessibilityIdentifier { textView.setAccessibilityIdentifier(editorAccessibilityIdentifier) }
        textView.registerForDraggedTypes([.fileURL, .png, .tiff])
        textView.delegate = context.coordinator
        textView.isRichText = false; textView.importsGraphics = false
        textView.drawsBackground = false; textView.backgroundColor = .clear
        textView.wantsLayer = true; textView.layer?.isOpaque = false
        textView.usesAdaptiveColorMappingForDarkAppearance = false
        textView.insertionPointColor = NSColor(named: "AccentColor") ?? .labelColor
        textView.textColor = .labelColor
        textView.allowsUndo = true
        textView.isAutomaticQuoteSubstitutionEnabled = false; textView.isAutomaticDashSubstitutionEnabled = false
        textView.isHorizontallyResizable = false; textView.isVerticallyResizable = true
        textView.autoresizingMask = [.width]
        textView.minSize = .zero
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        textView.placeholder = resolvedPlaceholder
        let isDark = isDarkOverride ?? (context.environment.colorScheme == .dark)
        textView.configureComposerTypography(preference: readingFont, fontScale: fontScale)
        textView.applyComposerColors(isDark: isDark)
        textView.string = text
        textView.applyComposerColors(isDark: isDark)
        layoutManager.ensureLayout(for: textContainer)
        context.coordinator.conversationID = conversationID
        bindHandlers(to: textView, coordinator: context.coordinator)
        context.coordinator.textView = textView
        scrollView.documentView = textView
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        guard let textView = scrollView.documentView as? MacAttachmentPasteTextView else { return }
        let isDark = isDarkOverride ?? (context.environment.colorScheme == .dark)
        textView.configureComposerTypography(preference: readingFont, fontScale: fontScale)
        textView.applyComposerColors(isDark: isDark)
        context.coordinator.parent = self
        if context.coordinator.conversationID != conversationID {
            context.coordinator.conversationID = conversationID
            context.coordinator.invalidateFocusPublication()
            context.coordinator.isReplacingConversation = true
            textView.unmarkText()
            textView.undoManager?.removeAllActions()
            context.coordinator.undoHistory = AppleMentionUndoHistory()
            textView.string = text
            textView.setSelectedRange(NSRange(location: (text as NSString).length, length: 0))
            textView.needsDisplay = true
            context.coordinator.isReplacingConversation = false
        }
        if textView.placeholder != resolvedPlaceholder { textView.placeholder = resolvedPlaceholder }
        if !focused.wrappedValue { context.coordinator.nativeFocusLostAwaitingPublication = false }
        bindHandlers(to: textView, coordinator: context.coordinator)
        if textView.string != text, !textView.hasMarkedText() {
            textView.string = text
            textView.applyComposerColors(isDark: isDark)
            if let container = textView.textContainer { textView.layoutManager?.ensureLayout(for: container) }
            textView.needsDisplay = true
        }
        if !textView.hasMarkedText() {
            if let request = mentionEditor.caretRequest, context.coordinator.lastCaret != request.revision {
                context.coordinator.lastCaret = request.revision
                if let previous = request.before {
                    let current = AppleMentionEditor.Snapshot(text: text, mentions: mentionEditor.mentions, caret: request.location)
                    context.coordinator.undoHistory.registerCompletion(textView.undoManager, before: previous, after: current) { [weak textView, weak coordinator = context.coordinator] expected, restored in
                        guard let textView, let coordinator, textView.string == expected.text else { return false }
                        coordinator.parent.mentionEditor.restore(restored.text, restored.mentions)
                        textView.string = restored.text
                        let range = NSRange(location: min(restored.caret, restored.text.utf16.count), length: 0)
                        textView.setSelectedRange(range); textView.scrollRangeToVisible(range)
                        return true
                    }
                }
                textView.setSelectedRange(NSRange(location: min(request.location, textView.string.utf16.count), length: 0))
                textView.scrollRangeToVisible(textView.selectedRange())
            }
            if let layout = textView.layoutManager, context.coordinator.styledText != textView.string || context.coordinator.styledMentions != mentionEditor.mentions {
                context.coordinator.styledText = textView.string
                context.coordinator.styledMentions = mentionEditor.mentions
                layout.removeTemporaryAttribute(.foregroundColor, forCharacterRange: NSRange(location: 0, length: textView.string.utf16.count))
                let mentionAccent = MacDesignTokens.Palette.fallbackNSColor(light: MacDesignTokens.Palette.Light.info, dark: MacDesignTokens.Palette.Dark.info)
                for mention in mentionEditor.mentions where NSMaxRange(mention.range) <= textView.string.utf16.count {
                    layout.addTemporaryAttributes([.foregroundColor: mentionAccent], forCharacterRange: mention.range)
                }
            }
        }
        let requestedFocus = context.coordinator.lastFocusRequest != focusRequest
        if requestedFocus {
            context.coordinator.lastFocusRequest = focusRequest
            context.coordinator.nativeFocusLostAwaitingPublication = false
        }
        if requestedFocus || (focused.wrappedValue && !context.coordinator.nativeFocusLostAwaitingPublication) {
            if textView.window?.firstResponder !== textView { textView.window?.makeFirstResponder(textView) }
            if requestedFocus, textView.window?.firstResponder !== textView {
                Self.scheduleRequestedFocusClaim(token: focusRequest, remainingPasses: 4, textView: textView, scrollView: scrollView, coordinator: context.coordinator)
            }
        }
    }

    private static func scheduleRequestedFocusClaim(
        token: Int, remainingPasses: Int, textView: MacAttachmentPasteTextView, scrollView: NSScrollView, coordinator: Coordinator
    ) {
        guard remainingPasses > 0 else { return }
        let delay: DispatchTimeInterval = remainingPasses == 4 ? .milliseconds(0) : remainingPasses == 3 ? .milliseconds(15) : remainingPasses == 2 ? .milliseconds(30) : .milliseconds(50)
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak textView, weak scrollView, weak coordinator] in
            guard let textView, let scrollView, let coordinator,
                  coordinator.lastFocusRequest == token, !coordinator.nativeFocusLostAwaitingPublication else { return }
            if let window = textView.window {
                if window.firstResponder === textView { return }
                if let responder = window.firstResponder, responder !== window, responder !== scrollView,
                   (responder is NSTextView || responder is NSTextField || responder is NSControl) { return }
                coordinator.nativeFocusLostAwaitingPublication = false
                if window.makeFirstResponder(textView), window.firstResponder === textView { return }
            }
            scheduleRequestedFocusClaim(token: token, remainingPasses: remainingPasses - 1, textView: textView, scrollView: scrollView, coordinator: coordinator)
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView scrollView: NSScrollView, context: Context) -> CGSize? {
        guard let textView = scrollView.documentView as? NSTextView else { return nil }
        // SwiftUI probes the editor with an unbounded proposal when sizing a
        // split pane. Only pass a concrete viewport width to TextKit.
        let proposed = proposal.width.flatMap { $0.isFinite && $0 < .greatestFiniteMagnitude ? $0 : nil }
        let viewport = scrollView.contentView.bounds.width
        let width = max(120, proposed ?? (viewport.isFinite ? viewport : 0))
        let height = proposal.height.flatMap { $0.isFinite && $0 < .greatestFiniteMagnitude ? $0 : nil }
        if !resolvedMaxHeight.isFinite {
            if let height { return CGSize(width: width, height: max(30, height)) }
            return MacComposerTextMeasurement.size(for: textView, width: width, maxHeight: 10_000)
        }
        let effectiveMaxHeight = height.map { min(resolvedMaxHeight, max(30, $0)) } ?? resolvedMaxHeight
        return MacComposerTextMeasurement.size(for: textView, width: width, maxHeight: effectiveMaxHeight)
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: MacComposerTextEditor
        var conversationID: String?
        var isReplacingConversation = false
        var previousSelection: NSRange?
        var lastCaret: UUID?
        var styledText: String?
        var styledMentions: [AppleDraftMention] = []
        var undoHistory = AppleMentionUndoHistory()
        var pendingEdit: (String, NSRange, String)?
        private var focusRevision = 0
        weak var textView: MacAttachmentPasteTextView?
        var lastFocusRequest = 0
        var nativeFocusLostAwaitingPublication = false

        init(parent: MacComposerTextEditor) { self.parent = parent }

        func textView(_ textView: NSTextView, shouldChangeTextIn affectedCharRange: NSRange, replacementString: String?) -> Bool {
            guard !isReplacingConversation, let replacementString else { return true }
            let range = parent.mentionEditor.deletionRange(affectedCharRange, replacement: replacementString)
            if range != affectedCharRange, !textView.hasMarkedText() {
                textView.insertText("", replacementRange: range)
                return false
            }
            pendingEdit = (textView.string, affectedCharRange, replacementString)
            return true
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard !isReplacingConversation, let view = notification.object as? NSTextView else { return }
            let selection = view.selectedRange(), composing = view.hasMarkedText()
            let next = parent.mentionEditor.caretRange(selection, previous: previousSelection)
            previousSelection = next
            if !composing, next != selection, NSMaxRange(next) <= view.string.utf16.count { view.setSelectedRange(next); return }
            Task { @MainActor [weak self, weak view] in
                guard let view, view.selectedRange() == selection else { return }
                self?.parent.mentionEditor.selectionChanged(selection, composing)
            }
        }

        func textDidChange(_ notification: Notification) {
            guard !isReplacingConversation, let textView = notification.object as? NSTextView else { return }
            // Never push intermediate CJK/IME marked text into SwiftUI state (prevents draft churn & attribute reset mid-composition).
            guard !textView.hasMarkedText() else {
                pendingEdit = nil
                return
            }
            if let (old, range, replacement) = pendingEdit,
               (old as NSString).replacingCharacters(in: range, with: replacement) == textView.string {
                pendingEdit = nil
                if undoHistory.restore(before: old, after: textView.string, undo: textView.undoManager, editor: parent.mentionEditor) { return }
                if parent.mentionEditor.applyEdit(old, range, replacement) {
                    let original = parent.mentionEditor.mentions
                    undoHistory.record(before: old, after: textView.string, original: original,
                                       current: AppleDraftMention.replacing(original, range: range, with: replacement))
                    return
                }
            }
            pendingEdit = nil
            parent.text = textView.string
        }

        func invalidateFocusPublication() { focusRevision &+= 1; nativeFocusLostAwaitingPublication = false }

        func publishFocus(_ isFocused: Bool) {
            focusRevision &+= 1
            let revision = focusRevision
            nativeFocusLostAwaitingPublication = !isFocused && parent.focused.wrappedValue
            Task { @MainActor [weak self] in
                await Task.yield()
                guard let self, self.focusRevision == revision else { return }
                if !isFocused, let textView = self.textView, textView.window?.firstResponder === textView {
                    self.nativeFocusLostAwaitingPublication = false
                    return
                }
                self.parent.focused.wrappedValue = isFocused
                if !isFocused { self.nativeFocusLostAwaitingPublication = false }
            }
        }
    }
}

private struct MacCircularComposerButtonStyle: ButtonStyle {
    var baseFill: Color = Color.primary.opacity(0.055)
    var isLightFill: Bool? = nil
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        MacCircularComposerButtonBody(label: configuration.label, baseFill: baseFill, isLightFill: isLightFill,
                                      isPressed: configuration.isPressed, isEnabled: isEnabled)
    }
}

private struct MacCircularComposerButtonBody<Label: View>: View {
    let label: Label; let baseFill: Color; let isLightFill: Bool?; let isPressed: Bool; let isEnabled: Bool
    @State private var isHovering = false
    @Environment(\.colorScheme) private var colorScheme

    private var overlayTint: Color {
        (isLightFill ?? (colorScheme != .dark)) ? Color.black.opacity(isPressed ? 0.18 : 0.10) : Color.white.opacity(isPressed ? 0.14 : 0.08)
    }

    var body: some View {
        label.frame(width: 32, height: 32)
            .background { Circle().fill(baseFill).overlay { if isEnabled && (isPressed || isHovering) { Circle().fill(overlayTint) } } }
            .contentShape(Circle())
            .opacity(isEnabled ? (isPressed ? 0.86 : 1) : 0.45)
            .onHover { isHovering = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovering = false } }
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovering)
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isPressed)
    }
}

struct MacComposerQuotedMessage: Equatable {
    let conversationID: String
    let preview: String
    let markdownBlock: String
}

extension MacApplicationPort: AppleLocalQueue {}

struct MacComposerView: View {
    var toolsetRuntime: MacApplicationPort? = nil
    var queueIsRemote = false
    var hostNotice: AppleHostConnectionNotice? = nil
    var checkHost: () -> Void = {}
    var resolveQueue: (() -> AppleConversationQueue)? = nil
    let state: MacComposerDisplayState
    let actions: MacComposerActionSink
    var composerFocused: FocusState<Bool>.Binding
    var focusRequest: Int = 0
    var isModelConfigured = true
    var leadingControls: AnyView = AnyView(EmptyView())
    var trailingControls: AnyView = AnyView(EmptyView())
    var mentionCommand: (String) -> Bool = { _ in false }
    var mentionEditor = AppleMentionEditor()
    var localCommand: () -> Bool = { false }
    var currentRunID: () -> String? = { nil }
    var queueCompletion: () -> (runID: String, accepted: Bool, successful: Bool)? = { nil }
    var quotedMessage: MacComposerQuotedMessage? = nil
    var onDismissQuote: ((MacComposerQuotedMessage) -> Void)? = nil
    var showsSlashCommands: Bool = false
    var onToggleSlashCommands: (() -> Void)? = nil
    @State private var fileImporterPresented = false
    @State private var fileImporterConversationID: String?
    @State private var fileImportFailure: (conversationID: String, message: String)?
    @State private var dropTargeted = false
    @State private var isInputHovered = false
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var attachmentThumbnails: [MacAttachment.ID: NSImage] = [:]
    @State private var queuedMessages: [AppleQueuedMessageItem] = []
    @State private var queueOwner: String?
    @State private var queueBusy = false
    @State private var queueFailed = false
    @State private var pendingQueueItem: String?
    @State private var queuedHere = Set<String>()
    @State private var predecessorRunID: String?
    @State private var steerItemID: String?
    @State private var queueChanged = false
    @State private var queueRevision = UUID()
    @Environment(\.macOpenFileReference) private var openFileReference

    private var queueRuntime: AppleConversationQueue { resolveQueue?() ?? .local(toolsetRuntime ?? MacApplicationPort.shared) }

    // Animate mutations only. A queue restored while opening a chat must
    // already be at its hit-test position when its controls appear.
    private func setQueuedMessagesAnimated(_ items: [AppleQueuedMessageItem]) {
        withAnimation(.spring(response: 0.28, dampingFraction: 0.86)) { queuedMessages = items }
    }

    private var queueHasExtras: Bool { !state.attachments.isEmpty || !mentionEditor.mentions.isEmpty }

    private var queueHint: String? {
        let command = ComposerCommand.parse(state.draft)
        if command?.command == .now, command?.argument.isEmpty == true {
            return queueOwner == state.conversationID && queuedMessages.isEmpty ? AppleQueueCopy.empty : nil
        }
        return state.isVisiblyRunning && queueHasExtras && (command == nil || command?.command == .now)
            ? AppleQueueCopy.textOnly : nil
    }

    private func handleLocalCommand() -> Bool {
        guard let parsed = ComposerCommand.parse(state.draft), parsed.command == .now else { return localCommand() }
        if parsed.argument.isEmpty {
            if let head = queuedMessages.first { steerQueuedMessage(head, consumeCommand: true) }
        } else if state.isVisiblyRunning {
            enqueueCurrentDraft(steerText: parsed.argument)
        } else if isModelConfigured {
            return localCommand()
        }
        return true
    }

    private func submitMessage() {
        guard actions.perform(.submit(conversationID: state.conversationID)) else { return }
        NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
    }

    private func mutateQueue(
        _ operation: AppleConversationQueue.Action, expectedRunID: String? = nil,
        completion: @escaping @MainActor (AppleConversationQueueResponse) -> Void = { _ in }
    ) {
        let id = state.conversationID, runtime = queueRuntime, revision = UUID()
        guard !queueBusy, pendingQueueItem == nil, queueOwner == id else { return }
        queueRevision = revision
        queueBusy = true
        queueFailed = false
        queueChanged = false
        Task { @MainActor in
            do {
                let result = try await runtime.apply(operation, to: id, expectedRunID: expectedRunID)
                guard queueRevision == revision, queueOwner == id else { return }
                queueBusy = false
                setQueuedMessagesAnimated(result.queuedMessages)
                completion(result)
            } catch {
                guard queueRevision == revision, queueOwner == id else { return }
                queueBusy = false
                if case MacApplicationServiceError.queuedMessageStale = error {
                    pauseQueue(stale: true)
                } else {
                    pauseQueue(stale: (error as? AppleRemoteHostServiceError)?.code == "queued_message_stale")
                    if queueIsRemote && (error as NSError).domain == NSURLErrorDomain { checkHost() }
                }
            }
        }
    }

    private func readQueue(_ runtime: AppleConversationQueue, owner: String, revision: UUID, verifyFailure: Bool = true) async {
        guard !owner.isEmpty else { return }
        do {
            let loaded = try await runtime.load(owner)
            guard !Task.isCancelled, queueOwner == owner, queueRevision == revision else { return }
            queuedMessages = loaded
            if !queueChanged { queueFailed = false }
        } catch {
            guard !Task.isCancelled, queueOwner == owner, queueRevision == revision else { return }
            queueFailed = true
            if verifyFailure && queueIsRemote && (error as NSError).domain == NSURLErrorDomain { checkHost() }
        }
    }

    private func pauseQueue(stale: Bool = false) {
        pendingQueueItem = nil
        queuedHere.removeAll()
        predecessorRunID = nil
        steerItemID = nil
        queueFailed = true
        queueChanged = stale
        let runtime = queueRuntime, owner = state.conversationID, revision = UUID()
        queueRevision = revision
        Task { @MainActor in
            guard let latest = try? await runtime.load(owner), owner == queueOwner, revision == queueRevision else { return }
            queueChanged = stale || latest != queuedMessages
            setQueuedMessagesAnimated(latest)
        }
    }

    // A local runner lives outside the daemon. Its queue must not cancel
    // an unrelated turn running in that daemon.
    private func queueTarget(_ active: String?) -> String {
        queueIsRemote ? (active ?? "") : ""
    }

    private func continueSteer(_ response: AppleConversationQueueResponse, after active: String?) {
        guard let selected = response.item?.id, response.queuedMessages.first?.id == selected else {
            pauseQueue(stale: true)
            return
        }
        steerItemID = selected
        predecessorRunID = active
        if let current = currentRunID() {
            guard current == active,
                  response.cancelledActiveRun || actions.perform(.stop(conversationID: state.conversationID)) else {
                pauseQueue(stale: true)
                return
            }
        } else {
            drainNextQueuedMessage()
        }
    }

    private func replaceQueueDraft(_ original: String, with value: String = "") {
        actions.perform(.replaceDraft(conversationID: state.conversationID, expected: original,
                                      revision: state.draftRevision, value: value))
    }

    private func enqueueCurrentDraft(steerText: String? = nil) {
        let original = state.draft
        let text = steerText ?? (original.hasPrefix("//") ? String(original.dropFirst()) : original)
        guard !queueHasExtras, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, isModelConfigured else { return }
        let previous = currentRunID()
        let quote = quotedMessage.flatMap { $0.conversationID == state.conversationID ? $0 : nil }
        let content = (quote?.markdownBlock ?? "") + text
        let steer = steerText != nil
        mutateQueue(steer ? .enqueueNow(content) : .enqueue(content),
                    expectedRunID: steer ? queueTarget(previous) : nil) { response in
            replaceQueueDraft(original)
            if let quote { onDismissQuote?(quote) }
            NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
            if steer {
                continueSteer(response, after: previous)
                return
            }
            if let id = response.item?.id, let previous {
                queuedHere.insert(id)
                predecessorRunID = previous
            }
            if currentRunID() == nil { drainNextQueuedMessage() }
        }
    }

    private func steerQueuedMessage(_ item: AppleQueuedMessageItem, consumeCommand: Bool = false) {
        let active = currentRunID()
        mutateQueue(.steer(item.id), expectedRunID: queueTarget(active)) { response in
            guard response.item?.id == item.id else { pauseQueue(stale: true); return }
            if consumeCommand { replaceQueueDraft(state.draft) }
            continueSteer(response, after: active)
        }
    }

    private func removeQueuedMessage(_ item: AppleQueuedMessageItem) {
        mutateQueue(.remove(item.id)) { response in
            queuedHere.remove(item.id)
            if steerItemID == item.id { steerItemID = nil }
            guard response.removed else { pauseQueue(stale: true); return }
            if quotedMessage == nil { replaceQueueDraft("", with: item.content) }
        }
    }

    private func drainNextQueuedMessage() {
        guard !queueBusy, !queueFailed, pendingQueueItem == nil, currentRunID() == nil,
              queueOwner == state.conversationID, let next = queuedMessages.first else { return }
        if let selected = steerItemID {
            steerItemID = nil
            guard selected == next.id, predecessorRunID == nil || queueCompletion()?.runID == predecessorRunID else {
                pauseQueue(stale: true)
                return
            }
        } else {
            guard queuedHere.contains(next.id), let previous = queueCompletion(),
                  previous.runID == predecessorRunID, previous.successful else {
                queuedHere.removeAll()
                predecessorRunID = nil
                return
            }
        }
        let owner = state.conversationID
        pendingQueueItem = next.id
        let started = actions.perform(.submitQueued(conversationID: owner, item: next) { result in
            guard queueOwner == owner, pendingQueueItem == next.id else { return }
            pendingQueueItem = nil
            guard let result else { pauseQueue(); return }
            queuedHere.remove(next.id)
            setQueuedMessagesAnimated(result.queuedMessages)
            if currentRunID() == nil { drainNextQueuedMessage() }
        })
        if started {
            predecessorRunID = currentRunID()
        } else {
            pauseQueue()
        }
    }

    var body: some View {
        VStack(spacing: 6) {
            HStack(spacing: 6) { leadingControls; Spacer(minLength: 0) }.padding(.horizontal, 6).opacity(0.78)
            if let queueHint {
                Text(verbatim: queueHint).font(.subheadline).foregroundStyle(.primary)
                    .frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 6).accessibilityIdentifier("mac-composer-queue-hint")
            }
            if hostNotice == nil && queueFailed && queueOwner == state.conversationID {
                MacInlineNotice(message: queueChanged ? AppleQueueCopy.stale : AppleQueueCopy.failure, kind: .failure,
                                dismiss: { queueFailed = false })
            }
            if queueOwner == state.conversationID && !queuedMessages.isEmpty {
                queuedMessagesTray.disabled(hostNotice != nil || queueBusy || pendingQueueItem != nil).transition(.asymmetric(insertion: .move(edge: .bottom).combined(with: .opacity), removal: .opacity))
            }
            hostNotice
            inputSurface
            if let notice = state.attachmentImportNotice {
                MacInlineNotice(message: notice, kind: .information, dismiss: { actions.perform(.dismissAttachmentImportNotice(conversationID: state.conversationID)) })
                    .accessibilityIdentifier("chat.attachments.import-notice")
            }
            if let failure = fileImportFailure, failure.conversationID == state.conversationID {
                MacInlineNotice(message: failure.message, kind: .failure, dismiss: { fileImportFailure = nil })
                    .accessibilityIdentifier("chat.attachments.import-error")
            }
            if state.permissionConfigurationState == .failed {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(MacDesignColor.warning).accessibilityHidden(true)
                    Text(state.permissionConfigurationState.title)
                        .font(.subheadline).foregroundStyle(.primary)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("mac-composer-permission-status")
                    Button(String(localized: "Refresh", table: "Chat")) {
                        actions.perform(.reloadPermissionConfiguration(conversationID: state.conversationID))
                    }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small).accessibilityIdentifier("mac-composer-permission-refresh")
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 4)
            }
            if let reason = state.submissionBlockReason {
                Text(reason).font(.callout).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("chat.composer.submission-block-reason")
            }
        }
        .task(id: [state.conversationID, queueIsRemote ? "remote" : "local", state.isHandedOff ? "away" : "here"]) {
            let conversationID = state.conversationID, runtime = queueRuntime, revision = UUID()
            queueOwner = conversationID
            pendingQueueItem = nil
            queuedHere.removeAll()
            predecessorRunID = nil
            steerItemID = nil
            queueChanged = false
            queueRevision = revision
            queueBusy = false
            queueFailed = false
            queuedMessages = []
            // Re-read the shared queue on return, even if the selected row never
            // changed. An earlier automatic-send grant belongs to the old owner.
            guard !state.isHandedOff, hostNotice == nil else { return }
            await readQueue(runtime, owner: conversationID, revision: revision)
        }
        .onChange(of: hostNotice != nil) { _, disconnected in
            guard !state.isHandedOff, queueIsRemote, queueOwner == state.conversationID else { return }
            if disconnected {
                queuedHere.removeAll()
                predecessorRunID = nil
                return
            }
            guard !queueBusy, pendingQueueItem == nil, let owner = queueOwner else { return }
            let revision = UUID(), runtime = queueRuntime
            queueRevision = revision
            Task { await readQueue(runtime, owner: owner, revision: revision, verifyFailure: false) }
        }
        .onChange(of: state.isVisiblyRunning) { wasRunning, nowRunning in
            guard !state.isHandedOff, wasRunning && !nowRunning && !queuedMessages.isEmpty,
                  queueOwner == state.conversationID else { return }
            if pendingQueueItem != nil {
                // A very short turn can finish before the daemon has confirmed
                // removal. Its acknowledgement will resume the queue once.
                if queueCompletion()?.accepted == true { return }
                pauseQueue()
                return
            }
            drainNextQueuedMessage()
        }
    }

    private var queuedMessagesTray: some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        let steerLabel = state.isVisiblyRunning ? AppleQueueCopy.interruptAndSend : AppleQueueCopy.steerNow
        return AppleMessageQueueTray(items: queuedMessages, visibleRows: 3, spacing: 5) { index, item in
            HStack(spacing: 8) {
                Text(verbatim: "\(index + 1)").font(.system(size: 10.5, weight: .semibold, design: .rounded)).foregroundStyle(.secondary)
                    .frame(width: 18, height: 18).background(Color.primary.opacity(0.06), in: Circle())
                Text(verbatim: item.content).font(.system(size: 13)).foregroundStyle(.primary).lineLimit(1).truncationMode(.tail)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .help(String(item.content.prefix(800)))
                Button { steerQueuedMessage(item) } label: {
                    HStack(spacing: 3) {
                        Image(systemName: "bolt.fill").font(.system(size: 9.5, weight: .semibold))
                        Text(verbatim: steerLabel).font(.system(size: 12, weight: .medium)).lineLimit(1)
                    }
                    .foregroundStyle(MacDesignColor.brand).padding(.horizontal, 9).frame(minHeight: 26).contentShape(Capsule())
                    .background(MacDesignColor.brand.opacity(colorScheme == .dark ? 0.16 : 0.10), in: Capsule())
                }
                .buttonStyle(.plain).layoutPriority(1).help(steerLabel).accessibilityIdentifier("mac-composer-queue-steer-\(item.id)")
                Button { removeQueuedMessage(item) } label: {
                    Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).foregroundStyle(.secondary)
                }
                .buttonStyle(MacInlineIconButtonStyle(size: 26)).help(AppleQueueCopy.queueRemove)
                .accessibilityLabel(AppleQueueCopy.queueRemove).accessibilityIdentifier("mac-composer-queue-remove-\(item.id)")
            }
            .padding(.horizontal, 8).padding(.vertical, 5)
            .background(Color.primary.opacity(colorScheme == .dark ? 0.05 : 0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .padding(.horizontal, 12).padding(.vertical, 9)
        .background(MacDesignColor.canvas, in: shape).clipShape(shape)
        .overlay { shape.strokeBorder(MacDesignColor.borderSubtle, lineWidth: 1) }
        .accessibilityElement(children: .contain).accessibilityIdentifier("mac-composer-queued-tray")
    }

    private var inputSurface: some View {
        let composerShape = RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        let isFocused = composerFocused.wrappedValue
        return VStack(spacing: 0) {
            if let quoted = quotedMessage, quoted.conversationID == state.conversationID { quotedMessageBar(quoted) }
            attachmentTray
            inputRow
            bottomToolbar
        }
        .background(MacDesignColor.canvas, in: composerShape).clipShape(composerShape)
        .overlay { composerShape.strokeBorder(composerStrokeColor, lineWidth: (dropTargeted || isFocused) ? 1.25 : 1) }
        .shadow(color: isFocused ? (colorScheme == .dark ? Color.black.opacity(0.24) : Color.black.opacity(0.06)) : .clear,
                radius: isFocused ? 8 : 0, y: isFocused ? 2 : 0)
        .onHover { isInputHovered = $0 }
        .animation(MacDesignTokens.Motion.responsive, value: dropTargeted)
        .animation(MacDesignTokens.Motion.responsive, value: composerFocused.wrappedValue)
        .animation(MacDesignTokens.Motion.responsive, value: isInputHovered)
        .fileImporter(isPresented: $fileImporterPresented, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            guard let conversationID = fileImporterConversationID else { return }
            fileImporterConversationID = nil
            switch result {
            case .success(let urls):
                Task { @MainActor in await Task.yield(); guard !Task.isCancelled else { return }; actions.perform(.importFiles(conversationID: conversationID, urls: urls)) }
            case .failure(let error):
                let failure = error as NSError
                guard failure.domain != NSCocoaErrorDomain || failure.code != NSUserCancelledError else { return }
                fileImportFailure = (conversationID, error.localizedDescription)
            }
        }
        .onDrop(of: [UTType.fileURL.identifier, UTType.image.identifier], isTargeted: $dropTargeted) { providers in
            actions.perform(.importDroppedAttachments(conversationID: state.conversationID, providers: providers))
        }
        .onPasteCommand(of: [.fileURL, .png, .tiff, .image]) { _ in
            actions.perform(.importPasteboardAttachments(conversationID: state.conversationID, pasteboard: .general))
        }
    }

    private func quotedMessageBar(_ quoted: MacComposerQuotedMessage) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "quote.opening").font(.system(size: 11, weight: .semibold)).foregroundStyle(.secondary).accessibilityHidden(true)
            HStack(spacing: 5) {
                Text(String(localized: "Quote")).font(.system(size: 12, weight: .semibold)).foregroundStyle(.secondary)
                Text(verbatim: "·").font(.system(size: 12)).foregroundStyle(.tertiary)
                Text(quoted.preview).font(.system(size: 12)).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { onDismissQuote?(quoted) } label: { Image(systemName: "xmark").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(.secondary) }
                .buttonStyle(MacInlineIconButtonStyle(size: 22))
                .help(String(localized: "Dismiss", table: "Chat")).accessibilityLabel(String(localized: "Dismiss", table: "Chat"))
                .accessibilityIdentifier("mac-composer-dismiss-quote")
        }
        .padding(.horizontal, 14).padding(.vertical, 8)
        .overlay(alignment: .bottom) { Rectangle().fill(MacDesignColor.hairline).frame(height: 1) }
        .accessibilityElement(children: .contain).accessibilityIdentifier("mac-composer-quoted-bar")
    }

    @ViewBuilder
    private var attachmentTray: some View {
        if !state.attachments.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 7) { ForEach(state.attachments) { attachmentChip($0) } }
                    .padding(.horizontal, 12).padding(.top, 10)
            }
            .task(id: state.attachments.map(\.id)) {
                let currentIDs = Set(state.attachments.map(\.id))
                attachmentThumbnails = attachmentThumbnails.filter { currentIDs.contains($0.key) }
                let pending = state.attachments.filter { attachmentThumbnails[$0.id] == nil && UTType(filenameExtension: $0.url.pathExtension)?.conforms(to: .image) == true }
                guard !pending.isEmpty else { return }
                let targets = pending.map { (id: $0.id, url: $0.url) }
                let loaded: [(MacAttachment.ID, NSImage)] = await Task.detached(priority: .utility) {
                    targets.compactMap { item in
                        let accessed = item.url.startAccessingSecurityScopedResource()
                        defer { if accessed { item.url.stopAccessingSecurityScopedResource() } }
                        return NSImage(contentsOf: item.url).map { (item.id, $0) }
                    }
                }.value
                guard !Task.isCancelled else { return }
                for (id, image) in loaded where currentIDs.contains(id) { attachmentThumbnails[id] = image }
            }
        }
    }

    private func attachmentChip(_ attachment: MacAttachment) -> some View {
        let removeLabel = String(format: String(localized: "Remove %@"), attachment.name)
        return HStack(spacing: 7) {
            Button { openFileReference(.init(url: attachment.url, line: nil, column: nil)) } label: {
                HStack(spacing: 7) {
                    if let image = attachmentThumbnails[attachment.id] {
                        Image(nsImage: image).resizable().scaledToFill().frame(width: 30, height: 30)
                            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                            .overlay { RoundedRectangle(cornerRadius: 6, style: .continuous).stroke(Color.primary.opacity(0.10), lineWidth: 0.5) }
                    } else {
                        Text(attachment.fileType).font(.system(size: 10, weight: .semibold)).foregroundStyle(Color.accentColor)
                            .frame(width: 30, height: 30)
                            .background(Color.accentColor.opacity(0.08), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    }
                    Text(attachment.name).font(.system(size: 11.5, weight: .medium)).foregroundStyle(.primary).lineLimit(1).truncationMode(.middle)
                    attachmentStatus(attachment)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain).help(String(format: String(localized: "Preview %@"), attachment.name))
            Button { actions.perform(.removeAttachment(conversationID: state.conversationID, attachmentID: attachment.id)) } label: {
                Image(systemName: "xmark").font(.system(size: 10, weight: .semibold))
            }
            .buttonStyle(MacInlineIconButtonStyle(size: 22)).help(removeLabel).accessibilityLabel(removeLabel)
        }
        .padding(.horizontal, 9).padding(.vertical, 6).frame(maxWidth: 196, alignment: .leading)
        .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.75) }
        .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
        .accessibilityElement(children: .contain).accessibilityLabel("\(attachment.name), \(attachmentAccessibilityStatus(attachment))")
        .contextMenu {
            Button(String(localized: "Preview")) { openFileReference(.init(url: attachment.url, line: nil, column: nil)) }
            Button(String(localized: "Reveal in Finder")) { NSWorkspace.shared.activateFileViewerSelecting([attachment.url]) }
            Button(String(localized: "Open with Default App")) { NSWorkspace.shared.open(attachment.url) }
            Button(String(localized: "Copy Path")) { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(attachment.url.path, forType: .string) }
            Divider()
            Button(String(localized: "Remove")) { actions.perform(.removeAttachment(conversationID: state.conversationID, attachmentID: attachment.id)) }
        }
    }

    @ViewBuilder
    private func attachmentStatus(_ attachment: MacAttachment) -> some View {
        switch attachment.status {
        case .extracting: ProgressView().controlSize(.mini)
        case .ready: Image(systemName: "checkmark.circle.fill").font(.system(size: 9)).foregroundStyle(MacDesignColor.success)
        case .failed: Image(systemName: "exclamationmark.circle.fill").font(.system(size: 9)).foregroundStyle(MacDesignColor.warning)
            .help(attachment.errorMessage ?? String(localized: "Extraction failed"))
        }
    }

    private func importPastedTextAttachment(_ text: String, conversationID: String) {
        let filename = AppleLongPastePolicy.nextFilename(existingNames: state.attachments.map(\.name))
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let fileURL = tempDir.appendingPathComponent(filename, isDirectory: false)
        defer { try? FileManager.default.removeItem(at: tempDir) }
        do {
            try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
            try Data(text.utf8).write(to: fileURL, options: .atomic)
            actions.perform(.importFiles(conversationID: conversationID, urls: [fileURL]))
        } catch { fileImportFailure = (conversationID, error.localizedDescription) }
    }

    private var inputRow: some View {
        HStack(alignment: .bottom, spacing: 9) {
            ZStack(alignment: .leading) {
                MacComposerTextEditor(
                    text: draftBinding, conversationID: state.conversationID, focused: composerFocused, focusRequest: focusRequest,
                    onPasteAttachments: { actions.perform(.importPasteboardAttachments(conversationID: state.conversationID, pasteboard: .general)) },
                    onPasteLongText: { importPastedTextAttachment($0, conversationID: state.conversationID) },
                    onDropAttachments: { actions.perform(.importPasteboardAttachments(conversationID: state.conversationID, pasteboard: $0)) },
                    onSubmit: {
                        if handleLocalCommand() { return }
                        guard isModelConfigured else { return }
                        if state.isVisiblyRunning && !Self.isSlashCommandDraft(state.draft) { enqueueCurrentDraft(); return }
                        submitMessage()
                    },
                    mentionCommand: mentionCommand, mentionEditor: mentionEditor, isDarkOverride: colorScheme == .dark
                )
                .focused(composerFocused).zIndex(1).accessibilityLabel(String(localized: "Message Nola"))
            }
            .frame(minHeight: 30, maxHeight: 132, alignment: .bottom).fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 16).padding(.top, 14).padding(.bottom, 8)
    }

    @Environment(\.locale) private var locale

    private var bottomToolbar: some View {
        HStack(alignment: .center, spacing: 6) {
            Button {
                fileImportFailure = nil; fileImporterConversationID = state.conversationID; fileImporterPresented = true
            } label: {
                Image(systemName: "plus").font(.system(size: 13.5, weight: .semibold)).foregroundStyle(.secondary)
            }
            .buttonStyle(MacCircularComposerButtonStyle(
                baseFill: colorScheme == .dark ? Color.white.opacity(0.08) : Color.primary.opacity(0.06), isLightFill: colorScheme != .dark
            ))
            .help(String(localized: "Attach Files")).accessibilityLabel(String(localized: "Attach Files")).layoutPriority(2)
            if let onToggleSlashCommands {
                let slashTitle = AppleContinuityText(locale)("slashCommands")
                Button(action: onToggleSlashCommands) {
                    Text(verbatim: "/")
                        .font(.system(size: 13.5, weight: .semibold, design: .monospaced))
                        .foregroundStyle(showsSlashCommands ? MacDesignColor.brand : Color.secondary)
                }
                .buttonStyle(MacCircularComposerButtonStyle(
                    baseFill: showsSlashCommands
                        ? MacDesignColor.brand.opacity(colorScheme == .dark ? 0.22 : 0.14)
                        : (colorScheme == .dark ? Color.white.opacity(0.08) : Color.primary.opacity(0.06)),
                    isLightFill: colorScheme != .dark
                ))
                .help(slashTitle + " (/)")
                .accessibilityLabel(slashTitle)
                .accessibilityIdentifier("mac-composer-slash-commands")
                .layoutPriority(2)
            }
            Spacer(minLength: 8)
            HStack(alignment: .center, spacing: 6) {
                trailingControls.fixedSize(horizontal: true, vertical: false)
                reasoningMenu.fixedSize(horizontal: true, vertical: false)
                sendOrStopButton.layoutPriority(2)
            }
        }
        .padding(.horizontal, 12).padding(.bottom, 10).padding(.top, 2)
    }

    nonisolated static func isSlashCommandDraft(_ draft: String) -> Bool { ComposerCommand.parse(draft) != nil }

    @ViewBuilder
    private var sendOrStopButton: some View {
        let running = state.isVisiblyRunning
        let command = ComposerCommand.parse(state.draft)
        let canQueue = running && command == nil && !queueHasExtras && isModelConfigured
            && !state.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let showSend = !running || command != nil || canQueue
        let disabled = command != nil
            ? (command?.command == .now && (queueHint != nil || queueBusy || pendingQueueItem != nil))
            : (running ? queueBusy || pendingQueueItem != nil : state.isPrimaryActionDisabled || !isModelConfigured)
        let sendLabel = canQueue ? AppleQueueCopy.queueSend
            : (command?.command == .now && running ? AppleQueueCopy.interruptAndSend : String(localized: "Send"))
        HStack(spacing: 6) {
            if showSend {
                Button {
                    if handleLocalCommand() { return }
                    if running { enqueueCurrentDraft() }
                    else { submitMessage() }
                } label: {
                    Image(systemName: "arrow.up").font(.system(size: 13, weight: .bold))
                        .foregroundStyle(disabled ? Color.secondary : MacDesignColor.onPrimaryAction)
                }
                .buttonStyle(MacCircularComposerButtonStyle(
                    baseFill: disabled ? Color.primary.opacity(0.08) : MacDesignColor.primaryAction,
                    isLightFill: disabled ? colorScheme != .dark : colorScheme == .dark
                ))
                .transition(.scale(scale: 0.85).combined(with: .opacity))
                .disabled(disabled)
                .help(sendLabel).accessibilityLabel(sendLabel)
                .accessibilityIdentifier(canQueue ? "mac-composer-queue-send" : "mac-composer-send")
            }
            if running {
                Button { actions.perform(.stop(conversationID: state.conversationID)) } label: {
                    Image(systemName: "stop.fill").font(.system(size: 11.5, weight: .bold)).foregroundStyle(.white)
                }
                .buttonStyle(MacCircularComposerButtonStyle(
                    baseFill: colorScheme == .dark ? Color(red: 0.84, green: 0.27, blue: 0.29) : MacDesignColor.danger,
                    isLightFill: false
                ))
                .transition(.scale(scale: 0.85).combined(with: .opacity))
                .accessibilityIdentifier("mac-composer-stop")
                .help(String(localized: "Stop")).accessibilityLabel(String(localized: "Stop"))
            }
        }
        .animation(.spring(response: 0.24, dampingFraction: 0.84), value: showSend)
        .animation(.spring(response: 0.24, dampingFraction: 0.84), value: running)
    }

    @ViewBuilder
    private var reasoningMenu: some View {
        if !state.reasoningOptions.isEmpty {
            Menu {
                ForEach(["automatic"] + state.reasoningOptions, id: \.self) { preference in
                    Button { actions.perform(.selectReasoningPreference(conversationID: state.conversationID, preference)) } label: {
                        if state.reasoningPreference == preference { Label { Text(verbatim: reasoningTitle(preference)) } icon: { Image(systemName: "checkmark") } }
                        else { Text(verbatim: reasoningTitle(preference)) }
                    }
                }
            } label: {
                Label { Text(verbatim: reasoningPillTitle(state.reasoningPreference)).lineLimit(1).truncationMode(.tail) }
                icon: { Image(systemName: "brain") }
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(state.reasoningPreference == "automatic" ? Color.secondary : MacDesignColor.brand)
            }
            .menuStyle(MacPillMenuStyle(height: 28)).help(reasoningTitle(state.reasoningPreference))
            .accessibilityLabel(String(localized: "Reasoning", table: "ModelCenter"))
            .accessibilityIdentifier("mac-composer-reasoning").disabled(state.isRunning)
        }
    }

    private func reasoningPillTitle(_ preference: String) -> String {
        if preference == "automatic" {
            let full = reasoningTitle(preference)
            return full.count > 4 ? String(localized: "Auto", table: "Chat") : full
        }
        return reasoningTitle(preference)
    }

    private func reasoningTitle(_ preference: String) -> String {
        Int(preference) != nil
            ? preference + " " + String(localized: "Tokens")
            : NSLocalizedString("reasoning.effort." + preference, tableName: "Reasoning", value: preference, comment: "Thinking effort")
    }

    private var draftBinding: Binding<String> {
        Binding(get: { state.draft }, set: { actions.perform(.updateDraft(conversationID: state.conversationID, value: $0)) })
    }

    private var composerStrokeColor: Color {
        if dropTargeted { return MacDesignColor.info }
        if composerFocused.wrappedValue { return MacDesignColor.brand.opacity(0.45) }
        if contrast == .increased { return colorScheme == .dark ? Color.white.opacity(0.28) : Color.black.opacity(0.22) }
        if isInputHovered { return colorScheme == .dark ? Color.white.opacity(0.18) : Color.black.opacity(0.14) }
        return MacDesignColor.borderSubtle
    }

    private func attachmentAccessibilityStatus(_ attachment: MacAttachment) -> String {
        switch attachment.status {
        case .extracting: return String(localized: "Processing")
        case .ready: return String(localized: "Ready")
        case .failed: return attachment.errorMessage ?? String(localized: "Failed")
        }
    }
}

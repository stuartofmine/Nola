// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Owns the native macOS chat composer, attachment input, and submission controls.

import AppKit
import SwiftUI
import UniformTypeIdentifiers

final class MacAttachmentPasteTextView: NSTextView {
    // Draft undo belongs to this editor, never the window's other fields.
    private let draftUndoManager = UndoManager()
    override var undoManager: UndoManager? { draftUndoManager }

    // Draw the hint through TextKit with the same container geometry as input.
    // A SwiftUI overlay has different font metrics and ignores native padding.
    var submitsReturn = true
    var pastedText: ((String) -> Void)?
    var placeholder: String = "" { didSet { needsDisplay = true } }
    var resolvedTextColor: NSColor = .labelColor
    var resolvedPlaceholderColor: NSColor = .placeholderTextColor

    override func didChangeText() {
        super.didChangeText()
        typingAttributes[.foregroundColor] = resolvedTextColor
        if !hasMarkedText(), let storage = textStorage, storage.length > 0 {
            storage.addAttribute(.foregroundColor, value: resolvedTextColor, range: NSRange(location: 0, length: storage.length))
        }
        needsDisplay = true
    }

    private static let lineHeightLayoutManager = NSLayoutManager()

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard string.isEmpty, !hasMarkedText(), !placeholder.isEmpty,
              let container = textContainer else { return }
        let style = (defaultParagraphStyle?.mutableCopy() as? NSMutableParagraphStyle) ?? NSMutableParagraphStyle()
        style.lineBreakMode = .byTruncatingTail
        let attrs: [NSAttributedString.Key: Any] = [
            .font: font ?? NSFont.systemFont(ofSize: 16),
            .foregroundColor: resolvedPlaceholderColor,
            .paragraphStyle: style,
        ]
        let origin = textContainerOrigin
        let padding = container.lineFragmentPadding
        let drawWidth = max(0, container.containerSize.width - padding * 2)
        let lineHeight = Self.lineHeightLayoutManager.defaultLineHeight(for: font ?? NSFont.systemFont(ofSize: 16))
        let drawRect = NSRect(x: origin.x + padding, y: origin.y, width: drawWidth, height: lineHeight + 2)
        (placeholder as NSString).draw(with: drawRect, options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine], attributes: attrs)
    }

    func applyComposerColors(isDark: Bool) {
        usesAdaptiveColorMappingForDarkAppearance = false
        let fg = isDark
            ? NSColor(srgbRed: 0.96, green: 0.97, blue: 0.99, alpha: 1.0)
            : NSColor(srgbRed: 0.08, green: 0.09, blue: 0.12, alpha: 1.0)
        let ph = isDark
            ? NSColor(srgbRed: 0.96, green: 0.97, blue: 0.99, alpha: 0.45)
            : NSColor(srgbRed: 0.08, green: 0.09, blue: 0.12, alpha: 0.42)
        resolvedTextColor = fg
        resolvedPlaceholderColor = ph
        let targetAppearanceName: NSAppearance.Name = isDark ? .darkAqua : .aqua
        if appearance?.name != targetAppearanceName {
            appearance = NSAppearance(named: targetAppearanceName)
        }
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

    private var appliedReadingFont: AppleReadingFontPreference?
    private var appliedFontScale: CGFloat?

    func configureComposerTypography(
        preference: AppleReadingFontPreference = .current,
        fontScale: CGFloat = AppleFontScalePreference.current.multiplier
    ) {
        let inputFont = preference.nsFont(size: 16 * fontScale)
        let fontChanged = appliedReadingFont != preference || appliedFontScale != fontScale || font != inputFont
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
        if fontChanged, !hasMarkedText(), let storage = textStorage, storage.length > 0 {
            storage.addAttribute(.font, value: inputFont, range: NSRange(location: 0, length: storage.length))
            if let container = textContainer {
                layoutManager?.ensureLayout(for: container)
            }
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

    var attachmentPasteHandler: (() -> Bool)?
    var attachmentDropHandler: ((NSPasteboard) -> Bool)?
    var submitHandler: (() -> Void)?
    var mentionHandler: ((String) -> Bool)?
    var focusChangeHandler: ((Bool) -> Void)?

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
        if attachmentPasteHandler?() == true {
            return
        }
        super.paste(sender)
        pastedText?(string)
    }

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        canImportAttachments(from: sender.draggingPasteboard) ? .copy : super.draggingEntered(sender)
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        if attachmentDropHandler?(sender.draggingPasteboard) == true {
            return true
        }
        return super.performDragOperation(sender)
    }

    func canImportAttachments(from pasteboard: NSPasteboard) -> Bool {
        pasteboard.canReadObject(
            forClasses: [NSURL.self, NSImage.self],
            options: [.urlReadingFileURLsOnly: true]
        )
            || pasteboard.availableType(from: [.png, .tiff]) != nil
    }

    override func keyDown(with event: NSEvent) {
        let isReturn = event.keyCode == 36 || event.keyCode == 76
        // Do not submit while an input method (IME) is composing marked text.
        // With CJK input methods, Return confirms the candidate composition and
        // must not be treated as a message send.
        let editingModifiers = event.modifierFlags.intersection([.shift, .option, .control, .command])
        // Holding Return must not accept another candidate or send another turn.
        // Marked text still belongs to the input method, including its repeats.
        if isReturn, (editingModifiers.isEmpty || editingModifiers == .command), !hasMarkedText(), event.isARepeat { return }
        if editingModifiers.isEmpty, !hasMarkedText(),
           let command = [126: "up", 125: "down", 53: "dismiss", 48: "accept", 36: "accept", 76: "accept"][Int(event.keyCode)],
           mentionHandler?(command) == true { return }
        if isReturn, editingModifiers == .command, !hasMarkedText(), !event.isARepeat {
            submitHandler?()
            return
        }
        if submitsReturn, MacAssistantPreferences.sendShortcut != "cmd_enter", isReturn, editingModifiers.isEmpty, !hasMarkedText() {
            submitHandler?()
            return
        }
        super.keyDown(with: event)
    }
}

/// Size negotiation must not resize or lay out the live NSTextView: AppKit may
/// reenter its enclosing SwiftUI layout while a proposal is being evaluated.
@MainActor
enum MacComposerTextMeasurement {
    private struct CacheKey: Equatable {
        let text: String
        let width: Int
        let maxHeight: Int
        let insetHeight: Int
        let lineFragmentPadding: Int
        let fontSize: Int
        let fontName: String
    }

    private static let sharedStorage = NSTextStorage()
    private static let sharedManager: NSLayoutManager = {
        let manager = NSLayoutManager()
        sharedStorage.addLayoutManager(manager)
        manager.addTextContainer(sharedContainer)
        return manager
    }()
    private static let sharedContainer = NSTextContainer(size: NSSize(width: CGFloat(400), height: CGFloat.greatestFiniteMagnitude))
    private static var lastKey: CacheKey?
    private static var lastSize: CGSize = .zero

    static func size(for textView: NSTextView, width: CGFloat, maxHeight: CGFloat = 132) -> CGSize {
        let padding = textView.textContainer?.lineFragmentPadding ?? 0
        let font = textView.font ?? NSFont.systemFont(ofSize: 16)
        let insets = textView.textContainerInset.height * 2
        let key = CacheKey(
            text: textView.string,
            width: Int(width.rounded()),
            maxHeight: Int(maxHeight.rounded()),
            insetHeight: Int(insets.rounded()),
            lineFragmentPadding: Int(padding.rounded()),
            fontSize: Int((font.pointSize * 10).rounded()),
            fontName: font.fontName
        )
        if let lastKey, lastKey == key {
            return lastSize
        }

        let manager = sharedManager
        sharedContainer.containerSize = NSSize(width: width, height: .greatestFiniteMagnitude)
        sharedContainer.lineFragmentPadding = padding
        sharedStorage.setAttributedString(textView.attributedString())
        manager.ensureLayout(for: sharedContainer)
        let lineHeight = max(
            textView.defaultParagraphStyle?.minimumLineHeight ?? 0,
            manager.defaultLineHeight(for: font)
        )
        let height = max(lineHeight, manager.usedRect(for: sharedContainer).height) + insets
        let measured = CGSize(width: width, height: min(maxHeight, max(30, height)))
        lastKey = key
        lastSize = measured
        return measured
    }
}

private struct MacComposerEditorPlaceholderKey: EnvironmentKey {
    static let defaultValue: String? = nil
}

private struct MacComposerEditorMaxHeightKey: EnvironmentKey {
    static let defaultValue: CGFloat? = nil
}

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
        guard contentSize.width > 0,
              let textView = documentView as? MacAttachmentPasteTextView else { return }
        let targetMinHeight = max(30, contentSize.height)
        if abs(textView.minSize.height - targetMinHeight) > 0.5 {
            textView.minSize = NSSize(width: 0, height: targetMinHeight)
        }
        var needsRelayout = false
        var frame = textView.frame
        if abs(frame.width - contentSize.width) > 0.5 {
            frame.size.width = contentSize.width
            needsRelayout = true
        }
        if frame.height < targetMinHeight - 0.5 {
            frame.size.height = targetMinHeight
            needsRelayout = true
        }
        if needsRelayout {
            textView.frame = frame
            textView.textContainer?.containerSize = NSSize(
                width: contentSize.width,
                height: CGFloat.greatestFiniteMagnitude
            )
            if let container = textView.textContainer {
                textView.layoutManager?.ensureLayout(for: container)
            }
            textView.needsDisplay = true
        }
    }

    override var acceptsFirstResponder: Bool {
        guard let textView = documentView as? MacAttachmentPasteTextView else { return false }
        return window?.firstResponder !== textView
    }

    override func becomeFirstResponder() -> Bool {
        if let textView = documentView as? MacAttachmentPasteTextView,
           let window, window.firstResponder === textView {
            return false
        }
        let accepted = super.becomeFirstResponder()
        if accepted {
            DispatchQueue.main.async { [weak self] in
                guard let self,
                      let textView = self.documentView as? MacAttachmentPasteTextView,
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

    private var readingFont: AppleReadingFontPreference {
        AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system
    }

    private var fontScale: CGFloat {
        (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }

    private var resolvedPlaceholder: String {
        placeholder ?? environmentPlaceholder ?? String(localized: "Message Nola")
    }

    private var resolvedMaxHeight: CGFloat {
        maxHeight ?? environmentMaxHeight ?? 132
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(parent: self)
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = MacComposerScrollView()
        scrollView.drawsBackground = false
        scrollView.backgroundColor = .clear
        scrollView.contentView.drawsBackground = false
        scrollView.borderType = .noBorder
        scrollView.hasHorizontalScroller = false
        scrollView.hasVerticalScroller = true
        scrollView.autohidesScrollers = true

        // Build an explicit TextKit 1 stack up front. Accessing `.layoutManager`
        // later in `updateNSView` on a default TextKit 2 NSTextView triggers an
        // abrupt mid-flight TextKit 2 -> TextKit 1 fallback that causes blank /
        // invisible text rendering on macOS 15 Sequoia.
        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        layoutManager.allowsNonContiguousLayout = false
        let textContainer = NSTextContainer(
            size: NSSize(width: 400, height: CGFloat.greatestFiniteMagnitude)
        )
        textContainer.lineFragmentPadding = 0
        textContainer.widthTracksTextView = true
        layoutManager.addTextContainer(textContainer)
        textStorage.addLayoutManager(layoutManager)

        let textView = MacAttachmentPasteTextView(
            frame: NSRect(x: 0, y: 0, width: 400, height: 36),
            textContainer: textContainer
        )
        if let editorAccessibilityIdentifier {
            textView.setAccessibilityIdentifier(editorAccessibilityIdentifier)
        }
        textView.registerForDraggedTypes([.fileURL, .png, .tiff])
        textView.delegate = context.coordinator
        textView.isRichText = false
        textView.importsGraphics = false
        textView.drawsBackground = false
        textView.backgroundColor = .clear
        textView.wantsLayer = true
        textView.layer?.isOpaque = false
        textView.usesAdaptiveColorMappingForDarkAppearance = false
        textView.insertionPointColor = NSColor(named: "AccentColor") ?? .labelColor
        textView.textColor = .labelColor
        textView.allowsUndo = true
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isHorizontallyResizable = false
        textView.isVerticallyResizable = true
        textView.autoresizingMask = [.width]
        textView.minSize = .zero
        textView.maxSize = NSSize(
            width: CGFloat.greatestFiniteMagnitude,
            height: CGFloat.greatestFiniteMagnitude
        )
        textView.placeholder = resolvedPlaceholder
        let isDark = isDarkOverride ?? (context.environment.colorScheme == .dark)
        textView.configureComposerTypography(preference: readingFont, fontScale: fontScale)
        textView.applyComposerColors(isDark: isDark)
        textView.string = text
        textView.applyComposerColors(isDark: isDark)
        layoutManager.ensureLayout(for: textContainer)
        context.coordinator.conversationID = conversationID
        textView.attachmentPasteHandler = onPasteAttachments
        textView.attachmentDropHandler = onDropAttachments
        textView.submitsReturn = submitsReturn
        textView.submitHandler = onSubmit
        textView.mentionHandler = mentionCommand
        textView.pastedText = mentionEditor.pasted
        textView.focusChangeHandler = { [weak coordinator = context.coordinator] in
            coordinator?.publishFocus($0)
        }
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
        if textView.placeholder != resolvedPlaceholder {
            textView.placeholder = resolvedPlaceholder
        }
        if !focused.wrappedValue { context.coordinator.nativeFocusLostAwaitingPublication = false }
        textView.attachmentPasteHandler = onPasteAttachments
        textView.attachmentDropHandler = onDropAttachments
        textView.submitsReturn = submitsReturn
        textView.submitHandler = onSubmit
        textView.mentionHandler = mentionCommand
        textView.pastedText = mentionEditor.pasted
        textView.focusChangeHandler = { [weak coordinator = context.coordinator] in
            coordinator?.publishFocus($0)
        }
        if textView.string != text, !textView.hasMarkedText() {
            textView.string = text
            textView.applyComposerColors(isDark: isDark)
            if let container = textView.textContainer {
                textView.layoutManager?.ensureLayout(for: container)
            }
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
                        textView.setSelectedRange(range)
                        textView.scrollRangeToVisible(range)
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
                let mentionAccent = MacDesignTokens.Palette.fallbackNSColor(
                    light: MacDesignTokens.Palette.Light.info,
                    dark: MacDesignTokens.Palette.Dark.info
                )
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
            if textView.window?.firstResponder !== textView {
                textView.window?.makeFirstResponder(textView)
            }
            if requestedFocus, textView.window?.firstResponder !== textView {
                Self.scheduleRequestedFocusClaim(
                    token: focusRequest,
                    remainingPasses: 4,
                    textView: textView,
                    scrollView: scrollView,
                    coordinator: context.coordinator
                )
            }
        }
    }

    private static func scheduleRequestedFocusClaim(
        token: Int,
        remainingPasses: Int,
        textView: MacAttachmentPasteTextView,
        scrollView: NSScrollView,
        coordinator: Coordinator
    ) {
        guard remainingPasses > 0 else { return }
        let delay: DispatchTimeInterval
        switch remainingPasses {
        case 4: delay = .milliseconds(0)
        case 3: delay = .milliseconds(15)
        case 2: delay = .milliseconds(30)
        default: delay = .milliseconds(50)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak textView, weak scrollView, weak coordinator] in
            guard let textView, let scrollView, let coordinator,
                  coordinator.lastFocusRequest == token,
                  !coordinator.nativeFocusLostAwaitingPublication else { return }
            if let window = textView.window {
                // Stop retrying once focus is already claimed by this editor.
                if window.firstResponder === textView {
                    return
                }
                // Respect user focus if another text editor or interactive control already holds focus.
                if let responder = window.firstResponder,
                   responder !== window,
                   responder !== scrollView,
                   (responder is NSTextView || responder is NSTextField || responder is NSControl) {
                    return
                }
                coordinator.nativeFocusLostAwaitingPublication = false
                if window.makeFirstResponder(textView), window.firstResponder === textView {
                    return
                }
            }
            scheduleRequestedFocusClaim(
                token: token,
                remainingPasses: remainingPasses - 1,
                textView: textView,
                scrollView: scrollView,
                coordinator: coordinator
            )
        }
    }

    func sizeThatFits(
        _ proposal: ProposedViewSize,
        nsView scrollView: NSScrollView,
        context: Context
    ) -> CGSize? {
        guard let textView = scrollView.documentView as? NSTextView else { return nil }
        let width = max(120, proposal.width ?? scrollView.bounds.width)
        if !resolvedMaxHeight.isFinite {
            if let proposedHeight = proposal.height, proposedHeight.isFinite {
                return CGSize(width: width, height: max(30, proposedHeight))
            }
            return MacComposerTextMeasurement.size(for: textView, width: width, maxHeight: 10_000)
        }
        let effectiveMaxHeight = proposal.height.map { min(resolvedMaxHeight, max(30, $0)) } ?? resolvedMaxHeight
        return MacComposerTextMeasurement.size(for: textView, width: width, maxHeight: effectiveMaxHeight)
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: MacComposerTextEditor
        var conversationID: String?
        var isReplacingConversation = false

        init(parent: MacComposerTextEditor) {
            self.parent = parent
        }

        var previousSelection: NSRange?
        var lastCaret: UUID?
        var styledText: String?
        var styledMentions: [AppleDraftMention] = []
        var undoHistory = AppleMentionUndoHistory()
        var pendingEdit: (String, NSRange, String)?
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
            // Delegate edits originate from the native event, not a SwiftUI
            // update. Commit before Return can submit; deferred writes can
            // otherwise restore a stale draft after send clears it.
            // The binding getter may still read the previous display snapshot.
            // Do not use it to suppress a native edit: insert then delete can
            // return to that old value before SwiftUI renders either change.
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

        private var focusRevision = 0
        weak var textView: MacAttachmentPasteTextView?
        var lastFocusRequest = 0
        var nativeFocusLostAwaitingPublication = false

        func invalidateFocusPublication() {
            focusRevision &+= 1
            nativeFocusLostAwaitingPublication = false
        }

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
                if !isFocused {
                    self.nativeFocusLostAwaitingPublication = false
                }
            }
        }

    }
}

private struct MacCircularComposerButtonStyle: ButtonStyle {
    var baseFill: Color = Color.primary.opacity(0.055)
    var isLightFill: Bool? = nil
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        MacCircularComposerButtonBody(
            label: configuration.label,
            baseFill: baseFill,
            isLightFill: isLightFill,
            isPressed: configuration.isPressed,
            isEnabled: isEnabled
        )
    }
}

private struct MacCircularComposerButtonBody<Label: View>: View {
    let label: Label
    let baseFill: Color
    let isLightFill: Bool?
    let isPressed: Bool
    let isEnabled: Bool
    @State private var isHovering = false
    @Environment(\.colorScheme) private var colorScheme

    private var overlayTint: Color {
        let lightFill = isLightFill ?? (colorScheme != .dark)
        if lightFill {
            return Color.black.opacity(isPressed ? 0.18 : 0.10)
        }
        return Color.white.opacity(isPressed ? 0.14 : 0.08)
    }

    var body: some View {
        label
            .frame(width: 32, height: 32)
            .background {
                Circle()
                    .fill(baseFill)
                    .overlay {
                        if isEnabled && (isPressed || isHovering) {
                            Circle().fill(overlayTint)
                        }
                    }
            }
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

struct MacComposerView: View {
    var toolsetRuntime: MacApplicationPort? = nil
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
    var quotedMessage: MacComposerQuotedMessage? = nil
    var onDismissQuote: (() -> Void)? = nil
    @State private var fileImporterPresented = false
    @State private var fileImporterConversationID: String?
    @State private var fileImportFailure: (conversationID: String, message: String)?
    @State private var dropTargeted = false
    @State private var isInputHovered = false
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var attachmentThumbnails: [MacAttachment.ID: NSImage] = [:]
    @State private var queuedMessages: [AppleQueuedMessageItem] = []
    @State private var isDrainingQueue = false
    @Environment(\.macOpenFileReference) private var openFileReference

    private var queueRuntime: MacApplicationPort {
        toolsetRuntime ?? MacApplicationPort.shared
    }

    private func submitMessage() {
        guard actions.perform(.submit(conversationID: state.conversationID)) else { return }
        NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
    }

    private func enqueueCurrentDraft() {
        let trimmed = state.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, isModelConfigured else { return }
        let conversationID = state.conversationID
        let runtime = queueRuntime
        actions.perform(.updateDraft(conversationID: conversationID, value: ""))
        NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
        Task.detached(priority: .userInitiated) {
            let response = try? runtime.enqueueConversationMessage(
                conversationID: conversationID,
                content: trimmed,
                mode: "queue"
            )
            await MainActor.run {
                guard let response else { return }
                withAnimation(.spring(response: 0.28, dampingFraction: 0.86)) {
                    queuedMessages = response.queuedMessages
                }
            }
        }
    }

    private func steerQueuedMessage(_ item: AppleQueuedMessageItem) {
        let conversationID = state.conversationID
        let runtime = queueRuntime
        let wasRunning = state.isVisiblyRunning
        NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
        Task.detached(priority: .userInitiated) {
            let response = try? runtime.steerQueuedMessageNow(
                conversationID: conversationID,
                itemID: item.id
            )
            await MainActor.run {
                if let response {
                    withAnimation(.spring(response: 0.28, dampingFraction: 0.86)) {
                        queuedMessages = response.queuedMessages
                    }
                }
                if wasRunning {
                    _ = actions.perform(.stop(conversationID: conversationID))
                    Task { @MainActor in
                        for _ in 0..<40 {
                            if !state.isVisiblyRunning { break }
                            try? await Task.sleep(for: .milliseconds(50))
                        }
                        if !state.isVisiblyRunning && !queuedMessages.isEmpty {
                            drainNextQueuedMessage()
                        }
                    }
                } else {
                    drainNextQueuedMessage()
                }
            }
        }
    }

    private func removeQueuedMessage(_ item: AppleQueuedMessageItem) {
        let conversationID = state.conversationID
        let runtime = queueRuntime
        let shouldRestoreDraft = state.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        Task.detached(priority: .userInitiated) {
            let response = try? runtime.removeQueuedMessage(
                conversationID: conversationID,
                itemID: item.id
            )
            await MainActor.run {
                if let response {
                    withAnimation(.spring(response: 0.28, dampingFraction: 0.86)) {
                        queuedMessages = response.queuedMessages
                    }
                }
                if shouldRestoreDraft {
                    _ = actions.perform(.updateDraft(conversationID: conversationID, value: item.content))
                }
            }
        }
    }

    private func drainNextQueuedMessage() {
        guard !isDrainingQueue, !queuedMessages.isEmpty else { return }
        isDrainingQueue = true
        let conversationID = state.conversationID
        let runtime = queueRuntime
        Task.detached(priority: .userInitiated) {
            let response = try? runtime.popNextQueuedMessage(conversationID: conversationID)
            await MainActor.run {
                defer { isDrainingQueue = false }
                guard let response else { return }
                withAnimation(.spring(response: 0.28, dampingFraction: 0.86)) {
                    queuedMessages = response.queuedMessages
                }
                guard let nextItem = response.item,
                      !nextItem.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                    return
                }
                _ = actions.perform(.updateDraft(conversationID: conversationID, value: nextItem.content))
                Task { @MainActor in
                    await Task.yield()
                    _ = actions.perform(.submit(conversationID: conversationID))
                }
            }
        }
    }

    var body: some View {
        VStack(spacing: 6) {
            HStack(spacing: 6) {
                leadingControls
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 6)
            .opacity(0.78)

            if !queuedMessages.isEmpty {
                queuedMessagesTray
                    .transition(.asymmetric(
                        insertion: .move(edge: .bottom).combined(with: .opacity),
                        removal: .opacity
                    ))
            }

            inputSurface
            if let notice = state.attachmentImportNotice {
                MacInlineNotice(
                    message: notice,
                    kind: .information,
                    dismiss: {
                        actions.perform(.dismissAttachmentImportNotice(conversationID: state.conversationID))
                    }
                )
                .accessibilityIdentifier("chat.attachments.import-notice")
            }
            if let failure = fileImportFailure, failure.conversationID == state.conversationID {
                MacInlineNotice(message: failure.message, kind: .failure, dismiss: { fileImportFailure = nil })
                    .accessibilityIdentifier("chat.attachments.import-error")
            }
            if state.permissionConfigurationState == .failed {
                HStack(spacing: 8) {
                    Text(state.permissionConfigurationState.title)
                        .font(.caption)
                        .foregroundStyle(MacDesignColor.warning)
                        .accessibilityIdentifier("mac-composer-permission-status")
                    Button(String(localized: "Refresh", table: "Chat")) {
                        actions.perform(.reloadPermissionConfiguration(conversationID: state.conversationID))
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .controlSize(.small)
                    .accessibilityIdentifier("mac-composer-permission-refresh")
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 4)
            }
            if let reason = state.submissionBlockReason {
                Text(reason)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("chat.composer.submission-block-reason")
            }
        }
        .animation(.spring(response: 0.28, dampingFraction: 0.86), value: queuedMessages)
        .task(id: state.conversationID) {
            let conversationID = state.conversationID
            let runtime = queueRuntime
            let loaded = await Task.detached(priority: .utility) {
                (try? runtime.conversationRuntimeSnapshot(conversationID: conversationID))?.queuedMessages ?? []
            }.value
            guard !Task.isCancelled, state.conversationID == conversationID else { return }
            queuedMessages = loaded
        }
        .onChange(of: state.isVisiblyRunning) { wasRunning, nowRunning in
            guard wasRunning && !nowRunning && !queuedMessages.isEmpty else { return }
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(60))
                guard !state.isVisiblyRunning else { return }
                drainNextQueuedMessage()
            }
        }
    }

    private var queuedMessagesTray: some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "clock")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                Text(verbatim: AppleQueueCopy.queuedHeader(count: queuedMessages.count))
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)
            }
            ForEach(Array(queuedMessages.enumerated()), id: \.element.id) { index, item in
                HStack(spacing: 8) {
                    Text(verbatim: "\(index + 1)")
                        .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                        .foregroundStyle(.secondary)
                        .frame(width: 18, height: 18)
                        .background(Color.primary.opacity(0.06), in: Circle())

                    Text(item.content)
                        .font(.system(size: 12.5))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity, alignment: .leading)

                    Button {
                        steerQueuedMessage(item)
                    } label: {
                        HStack(spacing: 3) {
                            Image(systemName: "bolt.fill")
                                .font(.system(size: 9.5, weight: .semibold))
                            Text(verbatim: AppleQueueCopy.steerNow)
                                .font(.system(size: 11, weight: .medium))
                        }
                        .foregroundStyle(MacDesignColor.brand)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3.5)
                        .background(
                            MacDesignColor.brand.opacity(colorScheme == .dark ? 0.16 : 0.10),
                            in: Capsule()
                        )
                    }
                    .buttonStyle(.plain)
                    .help(AppleQueueCopy.steerNow)
                    .accessibilityIdentifier("mac-composer-queue-steer-\(item.id)")

                    Button {
                        removeQueuedMessage(item)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(MacInlineIconButtonStyle(size: 22))
                    .help(AppleQueueCopy.queueRemove)
                    .accessibilityLabel(AppleQueueCopy.queueRemove)
                    .accessibilityIdentifier("mac-composer-queue-remove-\(item.id)")
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .background(
                    Color.primary.opacity(colorScheme == .dark ? 0.05 : 0.035),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(MacDesignColor.canvas, in: shape)
        .clipShape(shape)
        .overlay {
            shape.strokeBorder(MacDesignColor.borderSubtle, lineWidth: 1)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("mac-composer-queued-tray")
    }

    private var inputSurface: some View {
        let composerShape = RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        let isFocused = composerFocused.wrappedValue
        return VStack(spacing: 0) {
            if let quoted = quotedMessage, quoted.conversationID == state.conversationID {
                quotedMessageBar(quoted)
            }
            attachmentTray
            inputRow
            bottomToolbar
        }
        .background(MacDesignColor.canvas, in: composerShape)
        .clipShape(composerShape)
        .overlay {
            composerShape
                .strokeBorder(
                    composerStrokeColor,
                    lineWidth: (dropTargeted || isFocused) ? 1.25 : 1
                )
        }
        .shadow(
            color: isFocused
                ? (colorScheme == .dark ? Color.black.opacity(0.24) : Color.black.opacity(0.06))
                : Color.clear,
            radius: isFocused ? 8 : 0,
            y: isFocused ? 2 : 0
        )
        .onHover { isInputHovered = $0 }
        .animation(MacDesignTokens.Motion.responsive, value: dropTargeted)
        .animation(MacDesignTokens.Motion.responsive, value: composerFocused.wrappedValue)
        .animation(MacDesignTokens.Motion.responsive, value: isInputHovered)
        .fileImporter(
            isPresented: $fileImporterPresented,
            allowedContentTypes: [.item],
            allowsMultipleSelection: true
        ) { result in
            // The picker belongs to the draft that opened it, even if a
            // keyboard/menu navigation changes the selected conversation.
            guard let conversationID = fileImporterConversationID else { return }
            fileImporterConversationID = nil
            switch result {
            case .success(let urls):
                Task { @MainActor in
                    await Task.yield()
                    guard !Task.isCancelled else { return }
                    actions.perform(.importFiles(conversationID: conversationID, urls: urls))
                }
            case .failure(let error):
                let failure = error as NSError
                guard failure.domain != NSCocoaErrorDomain || failure.code != NSUserCancelledError else { return }
                fileImportFailure = (conversationID, error.localizedDescription)
            }
        }
        .onDrop(
            of: [UTType.fileURL.identifier, UTType.image.identifier],
            isTargeted: $dropTargeted
        ) { providers in
            actions.perform(.importDroppedAttachments(
                conversationID: state.conversationID,
                providers: providers
            ))
        }
        .onPasteCommand(of: [.fileURL, .png, .tiff, .image]) { _ in
            actions.perform(.importPasteboardAttachments(
                conversationID: state.conversationID,
                pasteboard: .general
            ))
        }
    }

    private func quotedMessageBar(_ quoted: MacComposerQuotedMessage) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "quote.opening")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)

            HStack(spacing: 5) {
                Text(String(localized: "Quote"))
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(.secondary)
                Text(verbatim: "·")
                    .font(.system(size: 12))
                    .foregroundStyle(.tertiary)
                Text(quoted.preview)
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                onDismissQuote?()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(MacInlineIconButtonStyle(size: 22))
            .help(String(localized: "Dismiss", table: "Chat"))
            .accessibilityLabel(String(localized: "Dismiss", table: "Chat"))
            .accessibilityIdentifier("mac-composer-dismiss-quote")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(MacDesignColor.hairline)
                .frame(height: 1)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("mac-composer-quoted-bar")
    }

    @ViewBuilder
    private var attachmentTray: some View {
        if !state.attachments.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 7) {
                    ForEach(state.attachments) { attachment in
                        attachmentChip(attachment)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.top, 10)
            }
            .task(id: state.attachments.map(\.id)) {
                let currentIDs = Set(state.attachments.map(\.id))
                attachmentThumbnails = attachmentThumbnails.filter { currentIDs.contains($0.key) }
                let pending = state.attachments.filter { attachmentThumbnails[$0.id] == nil }
                guard !pending.isEmpty else { return }
                let targets = pending.map { (id: $0.id, url: $0.url) }
                let loaded: [(MacAttachment.ID, NSImage)] = await Task.detached(priority: .utility) {
                    targets.compactMap { item in
                        let accessed = item.url.startAccessingSecurityScopedResource()
                        defer { if accessed { item.url.stopAccessingSecurityScopedResource() } }
                        guard let image = NSImage(contentsOf: item.url) else { return nil }
                        return (item.id, image)
                    }
                }.value
                guard !Task.isCancelled else { return }
                for (id, image) in loaded where currentIDs.contains(id) {
                    attachmentThumbnails[id] = image
                }
            }
        }
    }

    private func attachmentChip(_ attachment: MacAttachment) -> some View {
        HStack(spacing: 7) {
            Button {
                openFileReference(.init(url: attachment.url, line: nil, column: nil))
            } label: {
                HStack(spacing: 7) {
                    if let image = attachmentThumbnails[attachment.id] {
                        Image(nsImage: image)
                            .resizable()
                            .scaledToFill()
                            .frame(width: 30, height: 30)
                            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                            .overlay {
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .stroke(Color.primary.opacity(0.10), lineWidth: 0.5)
                            }
                    } else {
                        Text(attachment.fileType)
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(Color.accentColor)
                            .frame(width: 30, height: 30)
                            .background(
                                Color.accentColor.opacity(0.08),
                                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                            )
                    }
                    Text(attachment.name)
                        .font(.system(size: 11.5, weight: .medium))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    attachmentStatus(attachment)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(String(format: String(localized: "Preview %@"), attachment.name))
            Button {
                actions.perform(.removeAttachment(
                    conversationID: state.conversationID,
                    attachmentID: attachment.id
                ))
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .semibold))
            }
            .buttonStyle(MacInlineIconButtonStyle(size: 22))
            .help(String(format: String(localized: "Remove %@"), attachment.name))
            .accessibilityLabel(
                String(
                    format: String(localized: "Remove %@"),
                    attachment.name
                )
            )
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 6)
        .frame(maxWidth: 196, alignment: .leading)
        .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.75)
        }
        .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(attachment.name), \(attachmentAccessibilityStatus(attachment))")
        .contextMenu {
            Button(String(localized: "Preview")) { openFileReference(.init(url: attachment.url, line: nil, column: nil)) }
            Button(String(localized: "Reveal in Finder")) { NSWorkspace.shared.activateFileViewerSelecting([attachment.url]) }
            Button(String(localized: "Open with Default App")) { NSWorkspace.shared.open(attachment.url) }
            Button(String(localized: "Copy Path")) {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(attachment.url.path, forType: .string)
            }
            Divider()
            Button(String(localized: "Remove")) {
                actions.perform(.removeAttachment(
                    conversationID: state.conversationID,
                    attachmentID: attachment.id
                ))
            }
        }
    }

    @ViewBuilder
    private func attachmentStatus(_ attachment: MacAttachment) -> some View {
        switch attachment.status {
        case .extracting:
            ProgressView().controlSize(.mini)
        case .ready:
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 9))
                .foregroundStyle(MacDesignColor.success)
        case .failed:
            Image(systemName: "exclamationmark.circle.fill")
                .font(.system(size: 9))
                .foregroundStyle(MacDesignColor.warning)
                .help(attachment.errorMessage ?? String(localized: "Extraction failed"))
        }
    }

    private var inputRow: some View {
        HStack(alignment: .bottom, spacing: 9) {
            ZStack(alignment: .leading) {
                MacComposerTextEditor(
                    text: draftBinding,
                    conversationID: state.conversationID,
                    focused: composerFocused,
                    focusRequest: focusRequest,
                    onPasteAttachments: {
                        actions.perform(.importPasteboardAttachments(
                            conversationID: state.conversationID,
                            pasteboard: .general
                        ))
                    },
                    onDropAttachments: {
                        actions.perform(.importPasteboardAttachments(
                            conversationID: state.conversationID,
                            pasteboard: $0
                        ))
                    },
                    onSubmit: {
                        if localCommand() { return }
                        guard isModelConfigured else { return }
                        if state.isVisiblyRunning && !Self.isSlashCommandDraft(state.draft) {
                            enqueueCurrentDraft()
                            return
                        }
                        // A native edit can commit and Return can arrive before
                        // SwiftUI renders the next display snapshot. The action
                        // sink validates current draft and conversation authority.
                        submitMessage()
                    },
                    mentionCommand: mentionCommand, mentionEditor: mentionEditor,
                    isDarkOverride: colorScheme == .dark
                )
                .focused(composerFocused)
                .zIndex(1)
                .accessibilityLabel(String(localized: "Message Nola"))
            }
            .frame(minHeight: 30, maxHeight: 132, alignment: .bottom)
            .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 16)
        .padding(.top, 14)
        .padding(.bottom, 8)
    }

    private var bottomToolbar: some View {
        HStack(alignment: .center, spacing: 6) {
            // Left: Attach button
            Button {
                fileImportFailure = nil
                fileImporterConversationID = state.conversationID
                fileImporterPresented = true
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(MacCircularComposerButtonStyle(
                baseFill: colorScheme == .dark ? Color.white.opacity(0.08) : Color.primary.opacity(0.06),
                isLightFill: colorScheme != .dark
            ))
            .help(String(localized: "Attach Files"))
            .accessibilityLabel(String(localized: "Attach Files"))
            .layoutPriority(2)

            Spacer(minLength: 8)

            // Right: Execution (Model picker, Reasoning effort, Send/Stop)
            HStack(alignment: .center, spacing: 6) {
                trailingControls
                    .fixedSize(horizontal: true, vertical: false)
                reasoningMenu
                    .fixedSize(horizontal: true, vertical: false)
                sendOrStopButton
                    .layoutPriority(2)
            }
        }
        .padding(.horizontal, 12)
        .padding(.bottom, 10)
        .padding(.top, 2)
    }

    nonisolated static func isSlashCommandDraft(_ draft: String) -> Bool {
        ComposerCommand.parse(draft) != nil
    }

    nonisolated static func shouldShowStopAction(isVisiblyRunning: Bool, draft: String) -> Bool {
        isVisiblyRunning && !isSlashCommandDraft(draft)
    }

    nonisolated static func isPrimaryButtonDisabled(
        draft: String,
        isVisiblyRunning: Bool,
        isPrimaryActionDisabled: Bool,
        isModelConfigured: Bool
    ) -> Bool {
        !isSlashCommandDraft(draft) && (isPrimaryActionDisabled || (!isModelConfigured && !isVisiblyRunning))
    }

    @ViewBuilder
    private var sendOrStopButton: some View {
        let isSlashCommand = Self.isSlashCommandDraft(state.draft)
        let showsStopAction = Self.shouldShowStopAction(isVisiblyRunning: state.isVisiblyRunning, draft: state.draft)
        let hasQueueableDraft = showsStopAction && isModelConfigured && !state.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let isActiveSend = isSlashCommand || (state.canSend && isModelConfigured)
        let buttonFill: Color = showsStopAction
            ? (colorScheme == .dark ? Color(red: 0.84, green: 0.27, blue: 0.29) : MacDesignColor.danger)
            : (isActiveSend ? MacDesignColor.primaryAction : Color.primary.opacity(0.08))
        let buttonForeground: Color = showsStopAction
            ? Color.white
            : (isActiveSend ? MacDesignColor.onPrimaryAction : Color.secondary)
        HStack(spacing: 6) {
            if hasQueueableDraft {
                Button {
                    enqueueCurrentDraft()
                } label: {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 13, weight: .bold))
                        .foregroundStyle(MacDesignColor.onPrimaryAction)
                }
                .buttonStyle(MacCircularComposerButtonStyle(
                    baseFill: MacDesignColor.primaryAction,
                    isLightFill: colorScheme == .dark
                ))
                .transition(.scale(scale: 0.85).combined(with: .opacity))
                .help(AppleQueueCopy.queueSend)
                .accessibilityLabel(AppleQueueCopy.queueSend)
                .accessibilityIdentifier("mac-composer-queue-send")
            }

            Button {
                if localCommand() { return }
                if state.isVisiblyRunning {
                    actions.perform(.stop(conversationID: state.conversationID))
                } else if state.canSend && isModelConfigured {
                    submitMessage()
                }
            } label: {
                Image(systemName: showsStopAction ? "stop.fill" : "arrow.up")
                    .contentTransition(.symbolEffect(.replace))
                    .animation(.easeOut(duration: MacDesignTokens.Motion.selection), value: showsStopAction)
                    .font(.system(size: showsStopAction ? 11.5 : 13, weight: .bold))
                    .foregroundStyle(buttonForeground)
            }
            .buttonStyle(MacCircularComposerButtonStyle(
                baseFill: buttonFill,
                isLightFill: showsStopAction ? false : (isActiveSend ? (colorScheme == .dark) : (colorScheme != .dark))
            ))
            .disabled(Self.isPrimaryButtonDisabled(
                draft: state.draft,
                isVisiblyRunning: state.isVisiblyRunning,
                isPrimaryActionDisabled: state.isPrimaryActionDisabled,
                isModelConfigured: isModelConfigured
            ))
            .accessibilityIdentifier(showsStopAction ? "mac-composer-stop" : "mac-composer-send")
            .help(
                showsStopAction
                    ? String(localized: "Stop")
                    : String(localized: "Send")
            )
            .accessibilityLabel(
                showsStopAction
                    ? String(localized: "Stop")
                    : String(localized: "Send")
            )
        }
        .animation(.spring(response: 0.24, dampingFraction: 0.84), value: hasQueueableDraft)
    }

    @ViewBuilder
    private var reasoningMenu: some View {
        if !state.reasoningOptions.isEmpty {
            Menu {
                ForEach(["automatic"] + state.reasoningOptions, id: \.self) { preference in
                    Button {
                        actions.perform(.selectReasoningPreference(conversationID: state.conversationID, preference))
                    } label: {
                        if state.reasoningPreference == preference {
                            Label { Text(verbatim: reasoningTitle(preference)) } icon: { Image(systemName: "checkmark") }
                        } else { Text(verbatim: reasoningTitle(preference)) }
                    }
                }
            } label: {
                Label {
                    Text(verbatim: reasoningPillTitle(state.reasoningPreference))
                        .lineLimit(1)
                        .truncationMode(.tail)
                } icon: {
                    Image(systemName: "brain")
                }
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(state.reasoningPreference == "automatic" ? Color.secondary : MacDesignColor.brand)
            }
            .menuStyle(MacPillMenuStyle(height: 28))
            .help(reasoningTitle(state.reasoningPreference))
            .accessibilityLabel(String(localized: "Reasoning", table: "ModelCenter"))
            .accessibilityIdentifier("mac-composer-reasoning")
            .disabled(state.isRunning)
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
        if Int(preference) != nil {
            return preference + " " + String(localized: "Tokens")
        }
        return NSLocalizedString("reasoning.effort." + preference, tableName: "Reasoning", value: preference, comment: "Thinking effort")
    }

    private var draftBinding: Binding<String> {
        Binding(
            get: { state.draft },
            set: {
                actions.perform(.updateDraft(conversationID: state.conversationID, value: $0))
            }
        )
    }

    private var composerStrokeColor: Color {
        if dropTargeted { return MacDesignColor.info }
        if composerFocused.wrappedValue {
            return MacDesignColor.brand.opacity(0.45)
        }
        if contrast == .increased {
            return colorScheme == .dark ? Color.white.opacity(0.28) : Color.black.opacity(0.22)
        }
        if isInputHovered {
            return colorScheme == .dark ? Color.white.opacity(0.18) : Color.black.opacity(0.14)
        }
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

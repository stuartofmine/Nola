// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ChatComposer logic in the iOS UI layer.
// - Interfaces:
//   - ChatAttachmentParserHost
//   - ChatAttachmentDraft
//   - ChatComposer
// - APIs:
//   - none
//
import ImageIO
import SwiftUI
import PhotosUI
import UniformTypeIdentifiers
import UIKit

struct ChatAttachmentParserHost: Sendable {
    let baseURL: URL
    let token: String
    let pinnedCertificateSHA256: String?
}

struct ChatAttachmentImportResult: Sendable {
    let attachments: [ChatAttachmentDraft]
    let failedCount: Int
}

@MainActor
enum ChatComposerAccessibility {
    static func configure(
        _ view: UITextView,
        readingFont: AppleReadingFontPreference = .current,
        fontScale: CGFloat = AppleFontScalePreference.current.multiplier
    ) {
        view.adjustsFontForContentSizeCategory = true
        view.accessibilityLabel = L10n.chatInputPlaceholder
        let base = UIFont.preferredFont(forTextStyle: .body, compatibleWith: view.traitCollection)
        let descriptor = base.fontDescriptor.withDesign(readingFont.uiFontDesign) ?? base.fontDescriptor
        let font = UIFont(descriptor: descriptor, size: base.pointSize * fontScale)
        if view.font != font {
            view.font = font
            view.typingAttributes[.font] = font
            view.invalidateIntrinsicContentSize()
        }
    }
}

final class ChatPasteAwareTextView: UITextView {
    var pastedText: ((String) -> Void)?
    var onPasteFiles: (([URL]) -> Void)?
    var onPasteFailure: ((Error) -> Void)?
    var mentionsVisible = false
    var mentionCommand: (String) -> Bool = { _ in false }
    var onCommandSend: () -> Void = {}
    override var keyCommands: [UIKeyCommand]? {
        var commands: [UIKeyCommand] = []
        if markedTextRange == nil {
            let sendCommand = UIKeyCommand(
                input: "\r",
                modifierFlags: .command,
                action: #selector(handleCommandSend(_:))
            )
            sendCommand.wantsPriorityOverSystemBehavior = true
            commands.append(sendCommand)
        }
        if mentionsVisible, markedTextRange == nil {
            commands.append(contentsOf: [UIKeyCommand.inputUpArrow, UIKeyCommand.inputDownArrow, "\r", "\t", UIKeyCommand.inputEscape].map {
                let command = UIKeyCommand(input: $0, modifierFlags: [], action: #selector(chooseMention(_:)))
                command.wantsPriorityOverSystemBehavior = true
                return command
            })
        }
        return commands + (super.keyCommands ?? [])
    }
    @objc private func handleCommandSend(_ key: UIKeyCommand) {
        guard markedTextRange == nil else { return }
        onCommandSend()
    }
    @objc private func chooseMention(_ key: UIKeyCommand) {
        guard markedTextRange == nil else { return }
        _ = mentionCommand(key.input == UIKeyCommand.inputUpArrow ? "up"
            : key.input == UIKeyCommand.inputDownArrow ? "down"
            : key.input == UIKeyCommand.inputEscape ? "dismiss" : "accept")
    }

    override func paste(_ sender: Any?) {
        let pasteboard = UIPasteboard.general
        if let urls = pasteboard.urls, !urls.isEmpty, urls.allSatisfy(\.isFileURL) {
            onPasteFiles?(urls)
            return
        }
        // A copied web link belongs in the text draft. Only local files and
        // actual bitmap representations enter the attachment pipeline.
        if let image = pasteboard.image {
            Task.detached(priority: .userInitiated) { [weak self] in
                let url: URL? = {
                    guard let data = image.pngData() else { return nil }
                    let target = FileManager.default.temporaryDirectory
                        .appendingPathComponent("nola-pasted-image-\(UUID().uuidString).png")
                    guard (try? data.write(to: target, options: .atomic)) != nil else { return nil }
                    return target
                }()
                await MainActor.run { [weak self] in
                    if let url {
                        self?.onPasteFiles?([url])
                    } else {
                        self?.onPasteFailure?(CocoaError(.fileWriteUnknown))
                    }
                }
            }
            return
        }
        super.paste(sender)
        pastedText?(text)
    }
}

enum IOSDraftMentionReconciler {
    /// Computes the minimal UTF-16 replacement `(range, replacement)` that transforms `oldText` into `newText`.
    static func utf16Edit(from oldText: String, to newText: String) -> (range: NSRange, replacement: String)? {
        guard !oldText.utf16.elementsEqual(newText.utf16) else { return nil }
        let oldNS = oldText as NSString
        let newNS = newText as NSString
        let oldLen = oldNS.length
        let newLen = newNS.length
        let minLen = min(oldLen, newLen)

        var prefix = 0
        while prefix < minLen, oldNS.character(at: prefix) == newNS.character(at: prefix) {
            prefix += 1
        }

        // Keep edits on scalar boundaries when two emoji share a surrogate.
        if prefix > 0, prefix < newLen, UTF16.isLeadSurrogate(newNS.character(at: prefix - 1)) {
            prefix -= 1
        }
        var suffix = 0
        let remainingMin = min(oldLen - prefix, newLen - prefix)
        while suffix < remainingMin,
              oldNS.character(at: oldLen - 1 - suffix) == newNS.character(at: newLen - 1 - suffix) {
            suffix += 1
        }

        if suffix > 0, UTF16.isTrailSurrogate(newNS.character(at: newLen - suffix)) {
            suffix -= 1
        }
        let range = NSRange(location: prefix, length: oldLen - prefix - suffix)
        let replacement = newNS.substring(with: NSRange(location: prefix, length: newLen - prefix - suffix))
        return (range, replacement)
    }

    /// Re-anchors untouched draft mentions across committed edits (such as CJK IME commits
    /// or iOS autocorrect) and drops only mentions whose span was actually modified.
    static func reconcile(
        mentions: [AppleDraftMention],
        oldText: String,
        newText: String
    ) -> [AppleDraftMention] {
        guard !mentions.isEmpty else { return [] }
        guard let edit = utf16Edit(from: oldText, to: newText) else { return mentions }
        let adjusted = AppleDraftMention.replacing(mentions, range: edit.range, with: edit.replacement)
        let newNS = newText as NSString
        return adjusted.filter { mention in
            let range = mention.range
            return range.location >= 0
                && NSMaxRange(range) <= newNS.length
                && newNS.substring(with: range) == mention.label
        }
    }
}

struct ChatPasteAwareEditor: UIViewRepresentable {
    @Binding var text: String
    let isEditable: Bool
    let focus: Binding<Bool>
    let onPasteFiles: ([URL]) -> Void
    let onPasteFailure: (Error) -> Void
    var minimumHeight: CGFloat = 0
    var mentionsVisible = false
    var mentionCommand: (String) -> Bool = { _ in false }
    var mentionEditor = AppleMentionEditor()
    var onMarkedTextChange: (Bool) -> Void = { _ in }
    var onCommandSend: () -> Void = {}
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    private var readingFont: AppleReadingFontPreference {
        AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system
    }

    private var fontScale: CGFloat {
        (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeUIView(context: Context) -> ChatPasteAwareTextView {
        let view = ChatPasteAwareTextView()
        view.delegate = context.coordinator
        view.backgroundColor = .clear
        ChatComposerAccessibility.configure(view, readingFont: readingFont, fontScale: fontScale)
        view.textColor = UIColor(DesignTokens.contentColor)
        view.tintColor = UIColor(DesignTokens.actionColor)
        view.textContainerInset = UIEdgeInsets(top: 10, left: 0, bottom: 10, right: 0)
        view.textContainer.lineFragmentPadding = 0
        view.isScrollEnabled = true
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: ChatPasteAwareTextView, context: Context) {
        context.coordinator.parent = self
        view.mentionsVisible = mentionsVisible
        view.mentionCommand = mentionCommand
        view.onCommandSend = onCommandSend
        view.pastedText = mentionEditor.pasted
        ChatComposerAccessibility.configure(view, readingFont: readingFont, fontScale: fontScale)
        let inkColor = UIColor(DesignTokens.contentColor)
        if view.textColor != inkColor { view.textColor = inkColor }
        let tint = UIColor(DesignTokens.actionColor)
        if view.tintColor != tint { view.tintColor = tint }
        if view.markedTextRange == nil {
            if !(view.text ?? "").utf16.elementsEqual(text.utf16) { view.text = text }
            if let request = mentionEditor.caretRequest, context.coordinator.lastCaret != request.revision {
                context.coordinator.lastCaret = request.revision
                if let previous = request.before {
                    let current = AppleMentionEditor.Snapshot(text: text, mentions: mentionEditor.mentions, caret: request.location)
                    context.coordinator.undoHistory.registerCompletion(view.undoManager, before: previous, after: current) { [weak view, weak coordinator = context.coordinator] expected, restored in
                        guard let view, let coordinator, view.text == expected.text else { return false }
                        coordinator.parent.mentionEditor.restore(restored.text, restored.mentions)
                        view.text = restored.text
                        let range = NSRange(location: min(restored.caret, restored.text.utf16.count), length: 0)
                        view.selectedRange = range
                        view.scrollRangeToVisible(range)
                        return true
                    }
                }
                view.selectedRange = NSRange(location: min(request.location, view.text.utf16.count), length: 0)
                view.scrollRangeToVisible(view.selectedRange)
            }
            if context.coordinator.styledText != text || context.coordinator.styledMentions != mentionEditor.mentions {
                context.coordinator.styledText = text
                context.coordinator.styledMentions = mentionEditor.mentions
                view.textStorage.addAttribute(.foregroundColor, value: inkColor, range: NSRange(location: 0, length: view.textStorage.length))
                for mention in mentionEditor.mentions where NSMaxRange(mention.range) <= view.textStorage.length {
                    view.textStorage.addAttribute(.foregroundColor, value: view.tintColor as Any, range: mention.range)
                }
                view.typingAttributes[.foregroundColor] = inkColor
            }
        }
        view.onPasteFiles = onPasteFiles
        view.onPasteFailure = onPasteFailure
        // Disabling a focused UITextView synchronously resigns first responder.
        // UIKit then queries the hosting view while SwiftUI is updating its graph.
        if view.isEditable != isEditable && !view.isFirstResponder {
            view.isEditable = isEditable
        }
        guard view.window != nil, (isEditable && focus.wrappedValue) != view.isFirstResponder else { return }
        DispatchQueue.main.async { [weak view, weak coordinator = context.coordinator] in
            guard let view, let coordinator, view.window != nil, view.delegate === coordinator else { return }
            let current = coordinator.parent
            let wantsFocus = current.isEditable && current.focus.wrappedValue
            if !wantsFocus && view.isFirstResponder { view.resignFirstResponder() }
            if view.isEditable != current.isEditable { view.isEditable = current.isEditable }
            if wantsFocus && !view.isFirstResponder { view.becomeFirstResponder() }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: ChatPasteAwareTextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        let lineHeight = uiView.font?.lineHeight ?? 20
        let measured = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let composerHeight = min(max(lineHeight + 20, measured), lineHeight * 5 + 20)
        return CGSize(width: width, height: max(minimumHeight, composerHeight))
    }

    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: ChatPasteAwareEditor
        init(parent: ChatPasteAwareEditor) { self.parent = parent }

        var previousSelection: NSRange?
        var lastCaret: UUID?
        var styledText: String?
        var styledMentions: [AppleDraftMention] = []
        var undoHistory = AppleMentionUndoHistory()
        var pendingEdit: (String, NSRange, String)?
        func textView(_ textView: UITextView, shouldChangeTextIn range: NSRange, replacementText text: String) -> Bool {
            if text == "\n", textView.markedTextRange == nil, parent.mentionsVisible, parent.mentionCommand("accept") { return false }
            let full = parent.mentionEditor.deletionRange(range, replacement: text)
            if full != range, textView.markedTextRange == nil {
                textView.selectedRange = full
                textView.deleteBackward()
                return false
            }
            pendingEdit = (textView.text, range, text)
            return true
        }
        func textViewDidChangeSelection(_ textView: UITextView) {
            let selection = textView.selectedRange, composing = textView.markedTextRange != nil
            let next = parent.mentionEditor.caretRange(selection, previous: previousSelection)
            previousSelection = next
            if !composing, next != selection, NSMaxRange(next) <= textView.text.utf16.count { textView.selectedRange = next; return }
            Task { @MainActor [weak self, weak textView] in
                guard textView?.selectedRange == selection else { return }
                self?.parent.mentionEditor.selectionChanged(selection, composing)
            }
        }
        func textViewDidChange(_ textView: UITextView) {
            let isComposing = textView.markedTextRange != nil
            parent.onMarkedTextChange(isComposing)
            if isComposing {
                pendingEdit = nil
                return
            }
            if let (old, range, replacement) = pendingEdit,
               (old as NSString).replacingCharacters(in: range, with: replacement).utf16.elementsEqual((textView.text ?? "").utf16) {
                pendingEdit = nil
                if undoHistory.restore(before: old, after: textView.text, undo: textView.undoManager, editor: parent.mentionEditor) { return }
                if parent.mentionEditor.applyEdit(old, range, replacement) {
                    let original = parent.mentionEditor.mentions
                    undoHistory.record(before: old, after: textView.text, original: original,
                        current: AppleDraftMention.replacing(original, range: range, with: replacement))
                    return
                }
            }
            pendingEdit = nil
            let updatedText = textView.text ?? ""
            if !parent.text.utf16.elementsEqual(updatedText.utf16) {
                let previousText = parent.text
                if undoHistory.restore(before: previousText, after: updatedText, undo: textView.undoManager, editor: parent.mentionEditor) {
                    return
                }
                if let edit = IOSDraftMentionReconciler.utf16Edit(from: previousText, to: updatedText),
                   parent.mentionEditor.applyEdit(previousText, edit.range, edit.replacement) {
                    let original = parent.mentionEditor.mentions
                    undoHistory.record(before: previousText, after: updatedText, original: original,
                        current: AppleDraftMention.replacing(original, range: edit.range, with: edit.replacement))
                    return
                }
                parent.text = updatedText
            }
        }
        func textViewDidBeginEditing(_ textView: UITextView) {
            if !parent.focus.wrappedValue {
                DispatchQueue.main.async { [weak self] in
                    guard let self, !self.parent.focus.wrappedValue else { return }
                    self.parent.focus.wrappedValue = true
                }
            }
        }
        func textViewDidEndEditing(_ textView: UITextView) {
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.parent.onMarkedTextChange(false)
                if self.parent.focus.wrappedValue {
                    self.parent.focus.wrappedValue = false
                }
            }
        }
    }
}

nonisolated struct ChatAttachmentDraft: Identifiable, Codable, Equatable, Sendable {
    let id: UUID
    let name: String
    let typeLabel: String
    let sizeBytes: Int
    let extractedContent: String
    let isImage: Bool
    let imageBase64Data: String?
    let imageMimeType: String?
    let extractionLabel: String
    let contentDigest: String
    let importWarning: String?

    init(
        id: UUID = UUID(),
        name: String,
        typeLabel: String,
        sizeBytes: Int,
        extractedContent: String,
        isImage: Bool = false,
        imageBase64Data: String? = nil,
        imageMimeType: String? = nil,
        extractionLabel: String = NSLocalizedString(
            "chat.attachment.extraction.local_text",
            value: "Local text",
            comment: "Local text extraction method label"
        ),
        contentDigest: String = UUID().uuidString,
        importWarning: String? = nil
    ) {
        self.id = id
        self.name = name
        self.typeLabel = typeLabel
        self.sizeBytes = sizeBytes
        self.extractedContent = extractedContent
        self.isImage = isImage
        self.imageBase64Data = imageBase64Data
        self.imageMimeType = imageMimeType
        self.extractionLabel = extractionLabel
        self.contentDigest = contentDigest
        self.importWarning = importWarning
    }

    var localURL: URL? {
        ChatAttachmentStorage.existingURL(digest: contentDigest, filename: name)
    }

    var iconName: String {
        isImage ? "photo" : "doc.text"
    }

    var sizeLabel: String {
        ByteCountFormatter.string(fromByteCount: Int64(sizeBytes), countStyle: .file)
    }

    var displayLine: String {
        let imageLabel = NSLocalizedString(
            "chat.attachments.type.image",
            value: "Image",
            comment: "Attachment type label for images"
        )
        let documentLabel = NSLocalizedString(
            "chat.attachments.type.document",
            value: "Document",
            comment: "Attachment type label for documents"
        )
        let format = NSLocalizedString(
            "chat.attachments.display_line_format",
            value: "%@: %@ (%@)",
            comment: "Attachment display line format: type, name, file size"
        )
        return String(format: format, isImage ? imageLabel : documentLabel, name, sizeLabel)
    }

    static var supportedContentTypes: [UTType] {
        var types: [UTType] = [
            .image,
            .pdf,
            .text,
            .plainText,
            .rtf,
            .html,
            .json,
            .xml,
            .commaSeparatedText
        ]
        for ext in ["md", "markdown", "doc", "docx", "xls", "xlsx", "xlsm", "ods", "odt", "ppt", "pptx", "pages", "numbers", "key"] {
            if let type = UTType(filenameExtension: ext) {
                types.append(type)
            }
        }
        return types
    }

    static func importFiles(
        from result: Result<[URL], Error>,
        parserHost: ChatAttachmentParserHost? = nil,
        runtime: IOSApplicationRuntime? = nil
    ) async throws -> ChatAttachmentImportResult {
        try await ChatAttachmentPipeline.importFiles(from: result, parserHost: parserHost, runtime: runtime)
    }

    static func displaySummary(for attachments: [ChatAttachmentDraft]) -> String {
        guard !attachments.isEmpty else { return "" }
        return attachments.map(\.displayLine).joined(separator: "\n")
    }

    static func modelAttachments(for attachments: [ChatAttachmentDraft]) -> [ModelInput.Attachment] {
        attachments.compactMap { attachment in
            if !attachment.isImage {
                return ModelInput.Attachment(name: attachment.name, mimeType: "text/plain",
                                             base64Data: "", text: attachment.extractedContent)
            }
            guard let base64Data = attachment.imageBase64Data,
                  let mimeType = attachment.imageMimeType else {
                return nil
            }
            return ModelInput.Attachment(
                name: attachment.name,
                mimeType: mimeType,
                base64Data: base64Data
            )
        }
    }
}

struct ChatAttachmentMessagePayload: Codable, Equatable, Sendable {
    nonisolated static let metadataKey = "nola.attachments"

    struct Item: Codable, Equatable, Sendable {
        let name: String
        let url: String?
        let sizeBytes: Int64
    }

    let version: Int
    let items: [Item]

    static func encode(_ attachments: [ChatAttachmentDraft]) -> String? {
        guard !attachments.isEmpty else { return nil }
        let payload = ChatAttachmentMessagePayload(
            version: 1,
            items: attachments.map {
                Item(
                    name: $0.name,
                    url: $0.localURL?.absoluteString,
                    sizeBytes: Int64($0.sizeBytes)
                )
            }
        )
        guard let data = try? JSONEncoder().encode(payload) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func decode(from metadata: [String: String]) -> [Item] {
        guard let encoded = metadata[metadataKey],
              let data = encoded.data(using: .utf8),
              let payload = try? JSONDecoder().decode(ChatAttachmentMessagePayload.self, from: data),
              payload.version == 1 else {
            return []
        }
        return payload.items
    }
}

struct ChatComposer<AccessControl: View>: View {
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.iosOpenAttachmentPreview) private var openAttachmentInInspector
    @ScaledMetric(relativeTo: .body) private var editorMinimumHeight: CGFloat = 44
    @Binding var inputText: String
    let attachments: [ChatAttachmentDraft]
    let attachmentMessage: String?
    let isImportingAttachments: Bool

    let isEditable: Bool
    let isGenerating: Bool
    let focus: Binding<Bool>
    // Capture owner when opening the picker, not when its delayed result arrives.
    let onBeginAttachFiles: () -> (Result<[URL], Error>) -> Void
    let onRemoveAttachment: (UUID) -> Void
    let onSend: () -> Void
    let onStop: () -> Void
    var onQueueMessage: (() -> Void)? = nil
    var mentionsVisible = false
    var mentionCommand: (String) -> Bool = { _ in false }
    var mentionEditor = AppleMentionEditor()
    var draftOwner: ConversationComposerDraftStore.Owner? = nil
    var placeholderText: String? = nil
    let accessControl: AccessControl

    @State private var showAttachmentImporter = false
    @State private var showPhotosPicker = false
    @State private var selectedPhotoItems: [PhotosPickerItem] = []
    @State private var attachmentCompletion: ((Result<[URL], Error>) -> Void)?
    @State private var photoTransferTask: Task<Void, Never>?
    @State private var hasMarkedText = false
    private let composerButtonSize: CGFloat = 44

    private func tr(_ key: String, _ value: String, comment: String) -> String {
        NSLocalizedString(key, value: value, comment: comment)
    }

    private var canSend: Bool {
        isGenerating || (!isImportingAttachments && isEditable && (ComposerCommand.parse(inputText)?.command != nil || !inputText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty))
    }

    var body: some View {
        VStack(spacing: 0) {
            if !attachments.isEmpty {
                attachmentTray
                    .padding(.horizontal, 10)
                    .padding(.top, 10)
                    .padding(.bottom, 8)
                    .transition(.opacity)
                Rectangle()
                    .fill(DesignTokens.hairlineBorderColor(for: colorScheme))
                    .frame(height: 0.5)
                    .padding(.horizontal, 12)
            }

            if let attachmentMessage, !attachmentMessage.isEmpty {
                Text(attachmentMessage)
                    .font(.footnote)
                    .foregroundColor(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.top, 8)
                    .padding(.bottom, 2)
                    .transition(.opacity)
            }

            VStack(spacing: 2) {
                messageEditor
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 12)
                    .padding(.top, 8)
                    .padding(.bottom, 2)

                HStack(alignment: .center, spacing: 4) {
                    attachmentButton
                    accessControl
                    Spacer(minLength: 4)
                    sendButton
                }
                .padding(.horizontal, 6)
                .padding(.bottom, 5)
            }
        }
        .glassSurface(in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous),
                      strong: true, borderColor: focus.wrappedValue ? DesignTokens.focusBorderColor(for: colorScheme) : nil,
                      borderWidth: 0.75, interactive: false)
        .padding(.horizontal, 12)
        .tint(DesignTokens.actionColor)
        .padding(.top, 4)
        .padding(.bottom, 10)
        .animation(.snappy(duration: 0.24), value: attachments.count)
        .animation(.easeOut(duration: 0.18), value: attachmentMessage)
        .onDisappear(perform: cancelAttachmentPicker)
        // Dismissal also occurs after a successful selection. Only an explicit
        // cancellation should release the draft's pending import without files.
        .fileImporter(
            isPresented: $showAttachmentImporter,
            allowedContentTypes: ChatAttachmentDraft.supportedContentTypes,
            allowsMultipleSelection: true,
            onCompletion: { result in
                let completion = attachmentCompletion
                attachmentCompletion = nil
                completion?(result)
            },
            onCancellation: cancelAttachmentPicker
        )
        .photosPicker(
            isPresented: $showPhotosPicker,
            selection: $selectedPhotoItems,
            maxSelectionCount: 10,
            matching: .images
        )
        .onChange(of: showPhotosPicker) { _, isPresented in
            if !isPresented && selectedPhotoItems.isEmpty && photoTransferTask == nil && attachmentCompletion != nil {
                cancelAttachmentPicker()
            }
        }
        .onChange(of: selectedPhotoItems) { _, items in
            guard !items.isEmpty else { return }
            let picked = items
            selectedPhotoItems = []
            let completion = attachmentCompletion ?? onBeginAttachFiles()
            attachmentCompletion = nil
            photoTransferTask?.cancel()
            photoTransferTask = Task {
                var urls: [URL] = []
                for item in picked {
                    if Task.isCancelled { break }
                    if let data = try? await item.loadTransferable(type: Data.self) {
                        if Task.isCancelled { break }
                        let ext = item.supportedContentTypes.first?.preferredFilenameExtension ?? "jpg"
                        let tempURL = FileManager.default.temporaryDirectory
                            .appendingPathComponent("photo-\(UUID().uuidString).\(ext)")
                        if (try? data.write(to: tempURL, options: .atomic)) != nil {
                            urls.append(tempURL)
                        }
                    }
                }
                if Task.isCancelled {
                    for url in urls {
                        try? FileManager.default.removeItem(at: url)
                    }
                    await MainActor.run {
                        photoTransferTask = nil
                        completion(.failure(CocoaError(.userCancelled)))
                    }
                    return
                }
                await MainActor.run {
                    photoTransferTask = nil
                    if urls.isEmpty {
                        completion(.failure(CocoaError(.fileReadUnknown)))
                    } else {
                        completion(.success(urls))
                    }
                }
            }
        }
    }

    private var messageEditor: some View {
        ZStack(alignment: .topLeading) {
            if inputText.isEmpty && !hasMarkedText {
                let promptFontScale = (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
                let promptSize = UIFont.preferredFont(forTextStyle: .body).pointSize * promptFontScale
                composerPrompt
                    .font(.system(size: promptSize, design: (AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system).swiftUIDesign))
                    .padding(.top, 10)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
            ChatPasteAwareEditor(
                text: $inputText,
                isEditable: isEditable,
                focus: focus,
                onPasteFiles: { onBeginAttachFiles()(.success($0)) },
                onPasteFailure: { onBeginAttachFiles()(.failure($0)) },
                mentionsVisible: mentionsVisible,
                mentionCommand: mentionCommand, mentionEditor: mentionEditor,
                onMarkedTextChange: { marked in
                    if hasMarkedText != marked {
                        hasMarkedText = marked
                    }
                },
                onCommandSend: {
                    if isGenerating && !inputText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                       let onQueueMessage {
                        onQueueMessage()
                    } else if canSend && !isGenerating {
                        onSend()
                    }
                }
            )
            .id(draftOwner)
            .accessibilityIdentifier("chat.composer.input")
        }
            .frame(minHeight: editorMinimumHeight, alignment: .topLeading)
            .clipped()
    }

    private var sendButton: some View {
        let stopFill = colorScheme == .dark
            ? Color(red: 0.84, green: 0.27, blue: 0.29)
            : DesignTokens.dangerColor
        let hasQueueableDraft = isGenerating
            && onQueueMessage != nil
            && !inputText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return HStack(spacing: 2) {
            if hasQueueableDraft {
                Button {
                    NolaHaptics.selection()
                    onQueueMessage?()
                } label: {
                    Image("nola-arrow")
                        .renderingMode(.template)
                        .resizable()
                        .scaledToFit()
                        .frame(width: 16, height: 16)
                        .foregroundColor(DesignTokens.onActionColor)
                        .frame(width: 34, height: 34)
                        .background(Circle().fill(DesignTokens.actionColor))
                        .frame(width: composerButtonSize, height: composerButtonSize)
                }
                .frame(width: composerButtonSize, height: composerButtonSize)
                .contentShape(Rectangle())
                .buttonStyle(.nolaTactileControl)
                .transition(.scale(scale: 0.85).combined(with: .opacity))
                .accessibilityIdentifier("chat.composer.queue")
                .accessibilityLabel(AppleQueueCopy.queueSend)
            }

            Button {
                if isGenerating {
                    NolaHaptics.selection()
                    onStop()
                } else {
                    onSend()
                }
            } label: {
                Image(isGenerating ? "nola-stop" : "nola-arrow")
                    .renderingMode(.template)
                    .resizable()
                    .scaledToFit()
                    .frame(width: isGenerating ? 14 : 16, height: isGenerating ? 14 : 16)
                    .contentTransition(.opacity)
                    .foregroundColor(isGenerating ? Color.white : (canSend ? DesignTokens.onActionColor : disabledSendForeground))
                    .frame(width: 34, height: 34)
                    .background(
                        Circle()
                            .fill(isGenerating ? stopFill : (canSend ? DesignTokens.actionColor : disabledSendFill))
                    )
                    .scaleEffect(canSend || isGenerating ? 1.0 : 0.94)
                    .frame(width: composerButtonSize, height: composerButtonSize)
            }
            .frame(width: composerButtonSize, height: composerButtonSize)
            .contentShape(Rectangle())
            .buttonStyle(.nolaTactileControl)
            .disabled(!canSend)
            .animation(DesignTokens.streamRevealAnimation, value: canSend)
            .animation(DesignTokens.streamRevealAnimation, value: isGenerating)
            .accessibilityIdentifier("chat.composer.send")
            .accessibilityLabel(
                isGenerating
                    ? tr(
                        "chat.composer.stop_generation",
                        "Stop generation",
                        comment: "Accessibility label for stopping streaming generation"
                    )
                    : L10n.chatSend
            )
        }
        .animation(.spring(response: 0.24, dampingFraction: 0.84), value: hasQueueableDraft)
    }

    private func cancelAttachmentPicker() {
        photoTransferTask?.cancel()
        photoTransferTask = nil
        let completion = attachmentCompletion
        attachmentCompletion = nil
        completion?(.failure(CocoaError(.userCancelled)))
    }

    private var disabledSendFill: Color {
        colorScheme == .dark ? Color.white.opacity(0.10) : Color.black.opacity(0.06)
    }

    private var disabledSendForeground: Color {
        colorScheme == .dark ? Color.white.opacity(0.36) : Color.black.opacity(0.32)
    }

    private var inactiveComposerForeground: Color {
        DesignTokens.secondaryContentColor
    }

    private var composerPrompt: Text {
        Text(placeholderText ?? L10n.chatInputPlaceholder)
            .foregroundColor(inactiveComposerForeground)
    }

    private var attachmentButton: some View {
        Menu {
            Button {
                guard !showPhotosPicker, !isImportingAttachments else { return }
                cancelAttachmentPicker()
                attachmentCompletion = onBeginAttachFiles()
                dismissKeyboardForPicker()
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.16) {
                    guard attachmentCompletion != nil, !isImportingAttachments else { return }
                    showPhotosPicker = true
                }
            } label: {
                Label(
                    tr("chat.composer.attach_photos", "Photos", comment: "Menu item to pick photos"),
                    systemImage: "photo"
                )
            }
            .accessibilityIdentifier("chat.composer.attach.photos")

            Button {
                cancelAttachmentPicker()
                attachmentCompletion = onBeginAttachFiles()
                dismissKeyboardForPicker()
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.16) {
                    guard attachmentCompletion != nil else { return }
                    showAttachmentImporter = true
                }
            } label: {
                Label(
                    tr("chat.composer.attach_files", "Attach files", comment: "Menu item to pick files"),
                    systemImage: "doc"
                )
            }
            .accessibilityIdentifier("chat.composer.attach.files")
        } label: {
            ZStack {
                if isImportingAttachments {
                    ProgressView()
                        .controlSize(.small)
                } else {
                    Image("nola-plus")
                        .renderingMode(.template)
                        .resizable()
                        .scaledToFit()
                        .frame(width: 17, height: 17)
                        .foregroundColor(.secondary)
                }
            }
            .frame(width: 34, height: 34)
            .frame(width: composerButtonSize, height: composerButtonSize)
        }
        .buttonStyle(.nolaTactileControl)
        .disabled(!isEditable || isImportingAttachments)
        .accessibilityLabel(
            tr(
                "chat.composer.attach_files",
                "Attach files",
                comment: "Accessibility label for attaching files in chat composer"
            )
        )
        .accessibilityIdentifier("chat.composer.attach")
    }

    private func dismissKeyboardForPicker() {
        focus.wrappedValue = false
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap(\.windows)
            .first(where: \.isKeyWindow)?
            .endEditing(true)
    }

    private var attachmentTray: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(attachments) { attachment in
                    HStack(spacing: 6) {
                        Button {
                            if let url = attachment.localURL {
                                openAttachmentInInspector?(url)
                            }
                        } label: {
                            HStack(spacing: 7) {
                                if attachment.isImage, let base64 = attachment.imageBase64Data {
                                    ChatAttachmentThumbnailView(id: attachment.id.uuidString, base64: base64, fallbackIcon: attachment.iconName)
                                } else {
                                    Image(systemName: attachment.iconName)
                                        .font(.caption.weight(.semibold))
                                        .foregroundColor(DesignTokens.primaryColor)
                                        .frame(width: 24, height: 24)
                                        .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                }
                                Text(attachment.name)
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.primary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .frame(maxWidth: 220, alignment: .leading)
                            }
                            .frame(minHeight: 44)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(attachment.localURL == nil)
                        Button {
                            onRemoveAttachment(attachment.id)
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.caption)
                                .foregroundColor(.secondary)
                                .frame(minWidth: 44, minHeight: 44)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        .accessibilityLabel(
                            tr(
                                "chat.composer.remove_attachment",
                                "Remove attachment",
                                comment: "Accessibility label for removing an attachment chip"
                            )
                        )
                    }
                    .padding(.leading, 10)
                    .padding(.trailing, 4)
                    .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("chat.composer.attachment.\(attachment.id.uuidString)")
                }
            }
            .padding(.horizontal, 2)
        }
    }
}

/// Small thumbnail cache; decoding/downsampling happens off the main actor via ImageIO.
enum ChatAttachmentThumbnailCache {
    nonisolated(unsafe) private static let cache: NSCache<NSString, UIImage> = {
        let storage = NSCache<NSString, UIImage>()
        storage.countLimit = 48
        return storage
    }()

    nonisolated static let maxPixelSize: CGFloat = 96

    nonisolated private static func key(id: String, base64: String) -> NSString {
        "\(id):\(base64.count)" as NSString
    }

    /// Cheap synchronous lookup (never decodes).
    nonisolated static func cachedImage(id: String, base64: String) -> UIImage? {
        cache.object(forKey: key(id: id, base64: base64))
    }

    /// Decodes and downsamples off the caller's actor, then caches the small image.
    nonisolated static func loadImage(id: String, base64: String) async -> UIImage? {
        if let cached = cachedImage(id: id, base64: base64) { return cached }
        let thumb: UIImage? = await Task.detached(priority: .utility) {
            guard let data = Data(base64Encoded: base64) else { return nil }
            return downsample(data: data, maxPixelSize: maxPixelSize)
        }.value
        if let thumb { cache.setObject(thumb, forKey: key(id: id, base64: base64)) }
        return thumb
    }

    nonisolated static func downsample(data: Data, maxPixelSize: CGFloat) -> UIImage? {
        let sourceOptions = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithData(data as CFData, sourceOptions) else { return nil }
        let options = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelSize
        ] as CFDictionary
        guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options) else { return nil }
        return UIImage(cgImage: cg)
    }
}

private struct ChatAttachmentThumbnailView: View {
    let id: String
    let base64: String
    let fallbackIcon: String
    @State private var thumb: UIImage?

    var body: some View {
        Group {
            if let thumb = thumb ?? ChatAttachmentThumbnailCache.cachedImage(id: id, base64: base64) {
                Image(uiImage: thumb)
                    .resizable()
                    .scaledToFill()
                    .frame(width: 26, height: 26)
                    .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.12), lineWidth: 0.5)
                    }
            } else {
                Image(systemName: fallbackIcon)
                    .font(.caption.weight(.semibold))
                    .foregroundColor(DesignTokens.primaryColor)
                    .frame(width: 24, height: 24)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            }
        }
        .task(id: "\(id):\(base64.count)") {
            thumb = await ChatAttachmentThumbnailCache.loadImage(id: id, base64: base64)
        }
    }
}

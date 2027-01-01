// SPDX-License-Identifier: AGPL-3.0-only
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
        readingFont: AppleReadingFontPreference? = nil,
        fontScale: CGFloat = AppleFontScalePreference.current.multiplier
    ) {
        view.adjustsFontForContentSizeCategory = true
        view.accessibilityLabel = L10n.chatInputPlaceholder
        let base = UIFont.preferredFont(forTextStyle: .body, compatibleWith: view.traitCollection)
        let font = (readingFont ?? .current).uiFont(size: base.pointSize * fontScale)
        if view.font != font {
            view.font = font
            view.typingAttributes[.font] = font
            view.invalidateIntrinsicContentSize()
        }
    }
}

final class ChatPasteAwareTextView: UITextView {
    var pastedText: ((String) -> Void)?
    var onBeginAttachFiles: (() -> (Result<[URL], Error>) -> Void)?
    var existingAttachmentNames: [String] = []
    var mentionsVisible = false
    var mentionCommand: (String) -> Bool = { _ in false }
    var onCommandSend: () -> Void = {}

    override var keyCommands: [UIKeyCommand]? {
        var commands: [UIKeyCommand] = []
        if markedTextRange == nil {
            let sendCommand = UIKeyCommand(input: "\r", modifierFlags: .command, action: #selector(handleCommandSend(_:)))
            sendCommand.wantsPriorityOverSystemBehavior = true
            commands.append(sendCommand)
            if mentionsVisible {
                commands.append(contentsOf: [UIKeyCommand.inputUpArrow, UIKeyCommand.inputDownArrow, "\r", "\t", UIKeyCommand.inputEscape].map {
                    let command = UIKeyCommand(input: $0, modifierFlags: [], action: #selector(chooseMention(_:)))
                    command.wantsPriorityOverSystemBehavior = true
                    return command
                })
            }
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

    private func writePastedFile(_ producer: @Sendable @escaping () -> URL?) {
        // Reserve the current draft's import before yielding to the file writer.
        guard let finish = onBeginAttachFiles?() else { return }
        Task { @MainActor in
            let url = await Task.detached(priority: .userInitiated, operation: producer).value
            if let url { finish(.success([url])) } else { finish(.failure(CocoaError(.fileWriteUnknown))) }
        }
    }

    override func paste(_ sender: Any?) {
        // A handed-off chat accepts text only. Let UIKit insert the full
        // selection instead of staging a file with no attachment recipient.
        guard let onBeginAttachFiles else {
            super.paste(sender)
            pastedText?(text)
            return
        }
        let pasteboard = UIPasteboard.general
        if let urls = pasteboard.urls, !urls.isEmpty, urls.allSatisfy(\.isFileURL) {
            onBeginAttachFiles()(.success(urls))
            return
        }
        if let image = pasteboard.image {
            writePastedFile {
                guard let data = image.pngData() else { return nil }
                let target = FileManager.default.temporaryDirectory.appendingPathComponent("nola-pasted-image-\(UUID().uuidString).png")
                return (try? data.write(to: target, options: .atomic)) != nil ? target : nil
            }
            return
        }
        if let text = pasteboard.string, AppleLongPastePolicy.shouldConvertToFile(text) {
            let filename = AppleLongPastePolicy.nextFilename(existingNames: existingAttachmentNames)
            writePastedFile {
                let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
                let target = tempDir.appendingPathComponent(filename, isDirectory: false)
                do {
                    try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
                    try Data(text.utf8).write(to: target, options: .atomic)
                    return target
                } catch {
                    try? FileManager.default.removeItem(at: tempDir)
                    return nil
                }
            }
            return
        }
        super.paste(sender)
        pastedText?(text)
    }
}

enum IOSDraftMentionReconciler {
    static func utf16Edit(from oldText: String, to newText: String) -> (range: NSRange, replacement: String)? {
        guard !oldText.utf16.elementsEqual(newText.utf16) else { return nil }
        let oldNS = oldText as NSString, newNS = newText as NSString
        let oldLen = oldNS.length, newLen = newNS.length, minLen = min(oldLen, newLen)
        var prefix = 0
        while prefix < minLen, oldNS.character(at: prefix) == newNS.character(at: prefix) { prefix += 1 }
        if prefix > 0, prefix < newLen, UTF16.isLeadSurrogate(newNS.character(at: prefix - 1)) { prefix -= 1 }
        var suffix = 0
        let remainingMin = min(oldLen - prefix, newLen - prefix)
        while suffix < remainingMin, oldNS.character(at: oldLen - 1 - suffix) == newNS.character(at: newLen - 1 - suffix) { suffix += 1 }
        if suffix > 0, UTF16.isTrailSurrogate(newNS.character(at: newLen - suffix)) { suffix -= 1 }
        let range = NSRange(location: prefix, length: oldLen - prefix - suffix)
        let replacement = newNS.substring(with: NSRange(location: prefix, length: newLen - prefix - suffix))
        return (range, replacement)
    }

    static func reconcile(mentions: [AppleDraftMention], oldText: String, newText: String) -> [AppleDraftMention] {
        guard !mentions.isEmpty else { return [] }
        guard let edit = utf16Edit(from: oldText, to: newText) else { return mentions }
        let newNS = newText as NSString
        return AppleDraftMention.replacing(mentions, range: edit.range, with: edit.replacement).filter { mention in
            mention.range.location >= 0 && NSMaxRange(mention.range) <= newNS.length && newNS.substring(with: mention.range) == mention.label
        }
    }
}

struct ChatPasteAwareEditor: UIViewRepresentable {
    @Binding var text: String
    let isEditable: Bool
    let focus: Binding<Bool>
    var onPasteFiles: (([URL]) -> Void)? = nil
    var onPasteFailure: ((Error) -> Void)? = nil
    var onBeginAttachFiles: (() -> (Result<[URL], Error>) -> Void)? = nil
    var existingAttachmentNames: [String] = []
    var minimumHeight: CGFloat = 0
    var mentionsVisible = false
    var mentionCommand: (String) -> Bool = { _ in false }
    var mentionEditor = AppleMentionEditor()
    var onMarkedTextChange: (Bool) -> Void = { _ in }
    var onCommandSend: () -> Void = {}
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    private var readingFont: AppleReadingFontPreference { AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system }
    private var fontScale: CGFloat { (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier }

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
                view.textStorage.beginEditing()
                view.textStorage.addAttribute(.foregroundColor, value: inkColor, range: NSRange(location: 0, length: view.textStorage.length))
                for mention in mentionEditor.mentions where NSMaxRange(mention.range) <= view.textStorage.length {
                    view.textStorage.addAttribute(.foregroundColor, value: view.tintColor as Any, range: mention.range)
                }
                view.textStorage.endEditing()
                view.typingAttributes[.foregroundColor] = inkColor
            }
        }
        view.onBeginAttachFiles = onBeginAttachFiles
        view.existingAttachmentNames = existingAttachmentNames
        if view.isEditable != isEditable && !view.isFirstResponder { view.isEditable = isEditable }
        let requestedFocus = isEditable && focus.wrappedValue
        let previousFocus = context.coordinator.lastSyncedFocus
        context.coordinator.lastSyncedFocus = requestedFocus
        // Avoid dismissing an active keyboard simply because UIKit began editing before SwiftUI
        // flushed `focus.wrappedValue = true` asynchronously; only resign when `isEditable` turns
        // false or `focus` explicitly transitions from `true` to `false`.
        let shouldResign = view.isFirstResponder && (!isEditable || (previousFocus && !requestedFocus))
        let shouldFocus = !view.isFirstResponder && requestedFocus
        guard view.window != nil, shouldResign || shouldFocus else { return }
        DispatchQueue.main.async { [weak view, weak coordinator = context.coordinator] in
            guard let view, let coordinator, view.window != nil, view.delegate === coordinator else { return }
            let current = coordinator.parent
            let wantsFocus = current.isEditable && current.focus.wrappedValue
            if shouldResign && !wantsFocus && view.isFirstResponder { view.resignFirstResponder() }
            if view.isEditable != current.isEditable { view.isEditable = current.isEditable }
            if shouldFocus && wantsFocus && !view.isFirstResponder { view.becomeFirstResponder() }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: ChatPasteAwareTextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        let lineHeight = uiView.font?.lineHeight ?? 20
        let textValue = uiView.text ?? ""
        let key = Coordinator.HeightCacheKey(
            utf16Count: textValue.utf16.count,
            textHash: textValue.hashValue,
            widthBucket: Int((width * 2).rounded()),
            lineHeightBucket: Int((lineHeight * 10).rounded()),
            minimumHeightBucket: Int((minimumHeight * 10).rounded())
        )
        if let cached = context.coordinator.cachedHeight, cached.key == key {
            return CGSize(width: width, height: cached.height)
        }
        let measured = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let resolved = max(minimumHeight, min(max(lineHeight + 20, measured), lineHeight * 5 + 20))
        context.coordinator.cachedHeight = (key, resolved)
        return CGSize(width: width, height: resolved)
    }

    final class Coordinator: NSObject, UITextViewDelegate {
        struct HeightCacheKey: Equatable {
            let utf16Count: Int
            let textHash: Int
            let widthBucket: Int
            let lineHeightBucket: Int
            let minimumHeightBucket: Int
        }
        var cachedHeight: (key: HeightCacheKey, height: CGFloat)?
        var parent: ChatPasteAwareEditor
        init(parent: ChatPasteAwareEditor) { self.parent = parent }

        var previousSelection: NSRange?
        var lastCaret: UUID?
        var lastSyncedFocus = false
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
            if isComposing { pendingEdit = nil; return }
            let updatedText = textView.text ?? ""
            if let (old, range, replacement) = pendingEdit,
               (old as NSString).replacingCharacters(in: range, with: replacement).utf16.elementsEqual(updatedText.utf16) {
                pendingEdit = nil
                if undoHistory.restore(before: old, after: updatedText, undo: textView.undoManager, editor: parent.mentionEditor) { return }
                if parent.mentionEditor.applyEdit(old, range, replacement) {
                    let original = parent.mentionEditor.mentions
                    undoHistory.record(before: old, after: updatedText, original: original, current: AppleDraftMention.replacing(original, range: range, with: replacement))
                    return
                }
            }
            pendingEdit = nil
            if !parent.text.utf16.elementsEqual(updatedText.utf16) {
                let previousText = parent.text
                if undoHistory.restore(before: previousText, after: updatedText, undo: textView.undoManager, editor: parent.mentionEditor) { return }
                if let edit = IOSDraftMentionReconciler.utf16Edit(from: previousText, to: updatedText),
                   parent.mentionEditor.applyEdit(previousText, edit.range, edit.replacement) {
                    let original = parent.mentionEditor.mentions
                    undoHistory.record(before: previousText, after: updatedText, original: original, current: AppleDraftMention.replacing(original, range: edit.range, with: edit.replacement))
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
                if self.parent.focus.wrappedValue { self.parent.focus.wrappedValue = false }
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
    let document: AppleAttachmentDocument?
    let imageBase64Data: String?
    let imageMimeType: String?
    let extractionLabel: String
    let contentDigest: String
    let importWarning: String?

    init(
        id: UUID = UUID(), name: String, typeLabel: String, sizeBytes: Int, extractedContent: String,
        isImage: Bool = false, document: AppleAttachmentDocument? = nil, imageBase64Data: String? = nil, imageMimeType: String? = nil,
        extractionLabel: String = NSLocalizedString("chat.attachment.extraction.local_text", value: "Local text", comment: "Local text extraction method label"),
        contentDigest: String = UUID().uuidString, importWarning: String? = nil
    ) {
        self.id = id; self.name = name; self.typeLabel = typeLabel; self.sizeBytes = sizeBytes
        self.extractedContent = extractedContent; self.isImage = isImage; self.document = document
        self.imageBase64Data = imageBase64Data; self.imageMimeType = imageMimeType
        self.extractionLabel = extractionLabel; self.contentDigest = contentDigest; self.importWarning = importWarning
    }

    var localURL: URL? { ChatAttachmentStorage.existingURL(digest: contentDigest, filename: name) }
    var iconName: String { isImage ? "photo" : "doc.text" }
    var sizeLabel: String { ByteCountFormatter.string(fromByteCount: Int64(sizeBytes), countStyle: .file) }

    var displayLine: String {
        let typeTitle = isImage
            ? NSLocalizedString("chat.attachments.type.image", value: "Image", comment: "Attachment type label for images")
            : NSLocalizedString("chat.attachments.type.document", value: "Document", comment: "Attachment type label for documents")
        return String(format: NSLocalizedString("chat.attachments.display_line_format", value: "%@: %@ (%@)", comment: "Attachment display line format: type, name, file size"), typeTitle, name, sizeLabel)
    }

    // Resolving filename extensions asks Launch Services. Keep that work out of composer updates.
    static let supportedContentTypes: [UTType] = {
        var types: [UTType] = [.image, .movie, .video, .mpeg4Movie, .quickTimeMovie, .pdf, .text, .plainText, .rtf, .html, .json, .xml, .commaSeparatedText, .zip, .archive]
        for ext in ["mp4", "mov", "m4v", "webm", "md", "markdown", "doc", "docx", "xls", "xlsx", "xlsm", "ods", "odt", "ppt", "pptx", "pages", "numbers", "key", "zip", "tar", "gz", "tgz", "7z", "rar"] {
            if let type = UTType(filenameExtension: ext), !types.contains(type) { types.append(type) }
        }
        return types
    }()

    static func importFiles(from result: Result<[URL], Error>, parserHost: ChatAttachmentParserHost? = nil, runtime: IOSApplicationRuntime? = nil) async throws -> ChatAttachmentImportResult {
        try await ChatAttachmentPipeline.importFiles(from: result, parserHost: parserHost, runtime: runtime)
    }

    static func displaySummary(for attachments: [ChatAttachmentDraft]) -> String {
        attachments.map(\.displayLine).joined(separator: "\n")
    }

    static func modelAttachments(for attachments: [ChatAttachmentDraft]) throws -> [ModelInput.Attachment] {
        try attachments.map { attachment in
            try Task.checkCancellation()
            if !attachment.isImage {
                // A v2 draft saved before document type tracking may still own a PDF.
                let legacyPDF = attachment.name.lowercased().hasSuffix(".pdf") && attachment.localURL != nil
                if let document = attachment.document ?? (legacyPDF ? .pdf : nil) {
                    guard let url = attachment.localURL else { throw AppleAttachmentPipelineError.unavailable }
                    let data = try ChatAttachmentStorage.cachedFile(url, size: Int64(attachment.sizeBytes), digest: attachment.contentDigest)
                    return ModelInput.Attachment(name: attachment.name, mimeType: document.mimeType,
                        base64Data: try document.original(data, text: attachment.extractedContent) ?? "", text: attachment.extractedContent)
                }
                let mimeType: String
                if attachment.extractedContent.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    mimeType = UTType(filenameExtension: URL(fileURLWithPath: attachment.name).pathExtension.lowercased())?.preferredMIMEType ?? "application/octet-stream"
                } else {
                    mimeType = "text/plain"
                }
                return ModelInput.Attachment(name: attachment.name, mimeType: mimeType, base64Data: "", text: attachment.extractedContent)
            }
            guard let base64Data = attachment.imageBase64Data, let mimeType = attachment.imageMimeType else { throw AppleAttachmentPipelineError.imageNormalizationFailed }
            return ModelInput.Attachment(name: attachment.name, mimeType: mimeType, base64Data: base64Data)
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
        let payload = ChatAttachmentMessagePayload(version: 1, items: attachments.map { Item(name: $0.name, url: $0.localURL?.absoluteString, sizeBytes: Int64($0.sizeBytes)) })
        guard let data = try? AppleJSONCodec.encoder.encode(payload) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func decode(from metadata: [String: String]) -> [Item] {
        guard let data = metadata[metadataKey]?.data(using: .utf8),
              let payload = try? AppleJSONCodec.decoder.decode(ChatAttachmentMessagePayload.self, from: data),
              payload.version == 1 else { return [] }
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
    let onBeginAttachFiles: (() -> (Result<[URL], Error>) -> Void)?
    let onRemoveAttachment: (UUID) -> Void
    let onSend: () -> Void
    let onStop: () -> Void
    var permissionReady = true
    var queueReady = true
    var onQueueMessage: (() -> Void)? = nil
    var mentionsVisible = false
    var mentionCommand: (String) -> Bool = { _ in false }
    var mentionEditor = AppleMentionEditor()
    var draftOwner: ConversationComposerDraftStore.Owner? = nil
    var placeholderText: String? = nil
    var accessibilityPrefix: String = "chat.composer"
    var onToggleSlashCommands: (() -> Void)? = nil
    var isSlashCommandsVisible = false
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
        isGenerating || (permissionReady && !isImportingAttachments && isEditable && (!inputText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty))
    }

    var body: some View {
        VStack(spacing: 0) {
            if !attachments.isEmpty {
                attachmentTray.padding(.horizontal, 10).padding(.top, 10).padding(.bottom, 8).transition(.opacity)
                Rectangle().fill(DesignTokens.hairlineBorderColor(for: colorScheme)).frame(height: 0.5).padding(.horizontal, 12)
            }
            if let attachmentMessage, !attachmentMessage.isEmpty {
                Text(attachmentMessage)
                    .font(.footnote).foregroundColor(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16).padding(.top, 8).padding(.bottom, 2)
                    .transition(.opacity)
            }
            if isGenerating, onQueueMessage == nil, !isImportingAttachments {
                Text(verbatim: AppleQueueCopy.textOnly)
                    .font(.footnote).foregroundStyle(.primary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16).padding(.top, 8)
                    .accessibilityIdentifier("chat.queue.textOnly")
            }
            VStack(spacing: 2) {
                messageEditor.frame(maxWidth: .infinity).padding(.horizontal, 12).padding(.top, 8).padding(.bottom, 2)
                HStack(alignment: .center, spacing: 4) {
                    if onBeginAttachFiles != nil {
                        attachmentButton
                    }
                    accessControl
                    Spacer(minLength: 4)
                    sendButton
                }
                .padding(.horizontal, 6).padding(.bottom, 5)
            }
        }
        .glassSurface(in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous), strong: true, borderColor: focus.wrappedValue ? DesignTokens.focusBorderColor(for: colorScheme) : nil, borderWidth: 0.75, interactive: false)
        .padding(.horizontal, 12)
        .tint(DesignTokens.actionColor)
        .padding(.top, 4).padding(.bottom, 10)
        .animation(.snappy(duration: 0.24), value: attachments.count)
        .animation(.easeOut(duration: 0.18), value: attachmentMessage)
        .onDisappear(perform: cancelAttachmentPicker)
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
        .photosPicker(isPresented: $showPhotosPicker, selection: $selectedPhotoItems, maxSelectionCount: 10, matching: .any(of: [.images, .videos]))
        .onChange(of: showPhotosPicker) { _, isPresented in
            if !isPresented && selectedPhotoItems.isEmpty && photoTransferTask == nil && attachmentCompletion != nil { cancelAttachmentPicker() }
        }
        .onChange(of: selectedPhotoItems) { _, items in handleSelectedPhotos(items) }
    }

    private func handleSelectedPhotos(_ items: [PhotosPickerItem]) {
        guard !items.isEmpty else { return }
        selectedPhotoItems = []
        let completion = attachmentCompletion ?? onBeginAttachFiles?()
        attachmentCompletion = nil
        guard let completion else { return }
        photoTransferTask?.cancel()
        photoTransferTask = Task {
            var urls: [URL] = []
            for item in items {
                if Task.isCancelled { break }
                if let data = try? await item.loadTransferable(type: Data.self), !Task.isCancelled {
                    let isVideo = item.supportedContentTypes.contains(where: { $0.conforms(to: .movie) || $0.conforms(to: .video) })
                    let ext = item.supportedContentTypes.first?.preferredFilenameExtension ?? (isVideo ? "mp4" : "jpg")
                    let prefix = isVideo ? "video" : "photo"
                    let tempURL = FileManager.default.temporaryDirectory.appendingPathComponent("\(prefix)-\(UUID().uuidString).\(ext)")
                    if (try? data.write(to: tempURL, options: .atomic)) != nil { urls.append(tempURL) }
                }
            }
            if Task.isCancelled {
                urls.forEach { try? FileManager.default.removeItem(at: $0) }
                await MainActor.run { photoTransferTask = nil; completion(.failure(CocoaError(.userCancelled))) }
                return
            }
            await MainActor.run {
                photoTransferTask = nil
                completion(urls.isEmpty ? .failure(CocoaError(.fileReadUnknown)) : .success(urls))
            }
        }
    }

    private var messageEditor: some View {
        ZStack(alignment: .topLeading) {
            if inputText.isEmpty && !hasMarkedText {
                let readingFont = AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system
                let promptFontScale = (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
                Text(placeholderText ?? L10n.chatInputPlaceholder)
                    .foregroundColor(DesignTokens.secondaryContentColor)
                    .font(readingFont.swiftUIFont(size: UIFont.preferredFont(forTextStyle: .body).pointSize * promptFontScale))
                    .fontDesign(nil).padding(.top, 10)
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
            ChatPasteAwareEditor(
                text: $inputText, isEditable: isEditable, focus: focus,
                onBeginAttachFiles: onBeginAttachFiles,
                existingAttachmentNames: attachments.map(\.name),
                mentionsVisible: mentionsVisible, mentionCommand: mentionCommand, mentionEditor: mentionEditor,
                onMarkedTextChange: { if hasMarkedText != $0 { hasMarkedText = $0 } },
                onCommandSend: {
                    if isGenerating && queueReady && !hasMarkedText &&
                        !inputText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, let onQueueMessage {
                        onQueueMessage()
                    } else if canSend && !isGenerating {
                        onSend()
                    }
                }
            )
            .id(draftOwner)
            .accessibilityIdentifier("\(accessibilityPrefix).input")
        }
        .frame(minHeight: editorMinimumHeight, alignment: .topLeading)
        .clipped()
    }

    private var sendButton: some View {
        let stopFill = colorScheme == .dark ? Color(red: 0.84, green: 0.27, blue: 0.29) : DesignTokens.dangerColor
        let disabledFill = colorScheme == .dark ? Color.white.opacity(0.10) : Color.black.opacity(0.06)
        let disabledForeground = colorScheme == .dark ? Color.white.opacity(0.36) : Color.black.opacity(0.32)
        let hasQueueableDraft = isGenerating && onQueueMessage != nil && !inputText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return HStack(spacing: 2) {
            if hasQueueableDraft {
                Button {
                    NolaHaptics.selection()
                    onQueueMessage?()
                } label: {
                    Image("nola-arrow").renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 16, height: 16).foregroundColor(DesignTokens.onActionColor)
                        .frame(width: 34, height: 34).background(Circle().fill(DesignTokens.actionColor))
                        .frame(width: composerButtonSize, height: composerButtonSize)
                }
                .frame(width: composerButtonSize, height: composerButtonSize).contentShape(Rectangle())
                .buttonStyle(.nolaTactileControl)
                .transition(.scale(scale: 0.85).combined(with: .opacity))
                .accessibilityIdentifier(accessibilityPrefix == "chat.handoff" ? "chat.handoff.send" : "\(accessibilityPrefix).queue")
                .accessibilityLabel(AppleQueueCopy.queueSend)
                .disabled(!queueReady || hasMarkedText)
            }

            Button {
                if isGenerating { NolaHaptics.selection(); onStop() } else { onSend() }
            } label: {
                Image(isGenerating ? "nola-stop" : "nola-arrow").renderingMode(.template).resizable().scaledToFit()
                    .frame(width: isGenerating ? 14 : 16, height: isGenerating ? 14 : 16)
                    .contentTransition(.opacity)
                    .foregroundColor(isGenerating ? Color.white : (canSend ? DesignTokens.onActionColor : disabledForeground))
                    .frame(width: 34, height: 34)
                    .background(Circle().fill(isGenerating ? stopFill : (canSend ? DesignTokens.actionColor : disabledFill)))
                    .scaleEffect(canSend || isGenerating ? 1.0 : 0.94)
                    .frame(width: composerButtonSize, height: composerButtonSize)
            }
            .frame(width: composerButtonSize, height: composerButtonSize).contentShape(Rectangle())
            .buttonStyle(.nolaTactileControl)
            .disabled(!canSend)
            .animation(DesignTokens.streamRevealAnimation, value: canSend)
            .animation(DesignTokens.streamRevealAnimation, value: isGenerating)
            .accessibilityIdentifier(isGenerating && accessibilityPrefix == "chat.handoff" ? "chat.handoff.stop" : "\(accessibilityPrefix).send")
            .accessibilityLabel(isGenerating ? tr("chat.composer.stop_generation", "Stop generation", comment: "Accessibility label for stopping streaming generation") : L10n.chatSend)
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

    private func beginAttachmentPicker(present: @escaping () -> Void) {
        cancelAttachmentPicker()
        attachmentCompletion = onBeginAttachFiles?()
        guard attachmentCompletion != nil else { return }
        dismissKeyboardForPicker()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.16) {
            guard attachmentCompletion != nil else { return }
            present()
        }
    }

    private var attachmentButton: some View {
        Menu {
            Button {
                guard !showPhotosPicker, !isImportingAttachments else { return }
                beginAttachmentPicker { if !isImportingAttachments { showPhotosPicker = true } }
            } label: {
                Label(tr("chat.composer.attach_photos", "Photos", comment: "Menu item to pick photos"), systemImage: "photo")
            }
            .accessibilityIdentifier("chat.composer.attach.photos")

            Button {
                beginAttachmentPicker { showAttachmentImporter = true }
            } label: {
                Label(tr("chat.composer.attach_files", "Attach files", comment: "Menu item to pick files"), systemImage: "doc")
            }
            .accessibilityIdentifier("chat.composer.attach.files")
        } label: {
            ZStack {
                if isImportingAttachments {
                    ProgressView().controlSize(.small)
                } else {
                    Image("nola-plus").renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 17, height: 17).foregroundColor(.secondary)
                }
            }
            .frame(width: 34, height: 34).frame(width: composerButtonSize, height: composerButtonSize)
        }
        .buttonStyle(.nolaTactileControl)
        .disabled(!isEditable || isImportingAttachments)
        .accessibilityLabel(tr("chat.composer.attach_files", "Attach files", comment: "Accessibility label for attaching files in chat composer"))
        .accessibilityIdentifier("chat.composer.attach")
    }

    private func dismissKeyboardForPicker() {
        focus.wrappedValue = false
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows).first(where: \.isKeyWindow)?.endEditing(true)
    }

    private var attachmentTray: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(attachments) { attachment in
                    HStack(spacing: 6) {
                        Button {
                            if let url = attachment.localURL { openAttachmentInInspector?.wrappedValue = url }
                        } label: {
                            HStack(spacing: 7) {
                                if attachment.isImage, let base64 = attachment.imageBase64Data {
                                    ChatAttachmentThumbnailView(id: attachment.id.uuidString, base64: base64, fallbackIcon: attachment.iconName)
                                } else {
                                    Image(systemName: attachment.iconName).font(.caption.weight(.semibold)).foregroundColor(DesignTokens.primaryColor)
                                        .frame(width: 24, height: 24).background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: DesignTokens.radius_xs, style: .continuous))
                                }
                                Text(attachment.name).font(.caption.weight(.semibold)).foregroundStyle(.primary)
                                    .lineLimit(1).truncationMode(.middle).frame(maxWidth: 220, alignment: .leading)
                            }
                            .frame(minHeight: 44).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(attachment.localURL == nil)

                        Button { onRemoveAttachment(attachment.id) } label: {
                            Image(systemName: "xmark.circle.fill").font(.caption).foregroundColor(.secondary)
                                .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        .accessibilityLabel(tr("chat.composer.remove_attachment", "Remove attachment", comment: "Accessibility label for removing an attachment chip"))
                    }
                    .padding(.leading, 10).padding(.trailing, 4)
                    .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous).strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("chat.composer.attachment.\(attachment.id.uuidString)")
                }
            }
            .padding(.horizontal, 2)
        }
    }
}

private struct ChatAttachmentThumbnailView: View {
    let id: String
    let base64: String
    let fallbackIcon: String

    var body: some View {
        AppleInlineThumbnail(source: .init(kind: .attachment, id: id, encoded: base64)) { image in
            image.resizable().scaledToFill()
                .frame(width: 26, height: 26)
                .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_xs, style: .continuous))
                .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_xs, style: .continuous).strokeBorder(Color.primary.opacity(0.12), lineWidth: 0.5) }
        } placeholder: {
            Image(systemName: fallbackIcon).font(.caption.weight(.semibold)).foregroundColor(DesignTokens.primaryColor)
                .frame(width: 26, height: 26).background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: DesignTokens.radius_xs, style: .continuous))
        }
    }
}
